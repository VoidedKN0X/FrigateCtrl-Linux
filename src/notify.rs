// SPDX-License-Identifier: GPL-3.0-only
//! Alert notifications (AlertCheck.kt, AlertNotifier.kt, AlertActionReceiver.kt, Push.kt). Every 15
//! minutes or more (and straight away when a push arrives through ntfy) FrigateCtrl asks Frigate for
//! review items that are new since the last check and posts one notification for each, with the
//! snapshot, camera, objects and time. FrigateCtrl keeps running hidden for this, started at login,
//! as Android's WorkManager job does.
//!
//! Instant alerts: FrigateCtrl subscribes to its own unguessable topic on an ntfy server over one long
//! HTTP connection. A forwarder (Home Assistant, an MQTT bridge) posts Frigate's frigate/reviews
//! messages there. A push is only a wake-up call: at most a review id is taken from it, and only
//! what the Frigate server answers is notified.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use adw::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{J, api, frigate};
use crate::data::{lock, prefs, session};
use crate::i18n::{f, t};
use crate::{ntfyctrl, rt};

/// At most this many notifications per check, newest first; the rest are only marked as seen.
const MAX_POSTS: usize = 8;
/// A check never looks further back than this, however long the phone was off.
const MAX_LOOKBACK: i64 = 6 * 3600;
/// Overlap with the previous check, so a review item that started just before it isn't missed.
const OVERLAP: i64 = 300;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// Seconds of the last successful check (0 = never).
    last_check: i64,
    /// Review items already notified ("<id>" or "<id>#a" for one that became an alert), with their start.
    seen: BTreeMap<String, i64>,
    /// A random secret in every notification's actions, so only FrigateCtrl's own notifications act.
    secret: String,
}

pub fn state_path() -> PathBuf {
    prefs::data_dir().join("notify_state.json")
}

/// What couldn't be written (a full phone): else every check would show the same alerts again.
static UNWRITTEN: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

fn read_state() -> State {
    let kept = UNWRITTEN.lock().unwrap().clone();
    kept.unwrap_or_else(|| crate::intact::load(&state_path()))
}

fn write_state(s: &State) {
    let mut kept = UNWRITTEN.lock().unwrap();
    *kept = (!prefs::write_json(&state_path(), s)).then(|| s.clone());
}

/// Which alerts were already shown goes too ("Forgot PIN?").
pub fn forget_seen() {
    *UNWRITTEN.lock().unwrap() = None;
    let _ = std::fs::remove_file(state_path());
}

fn new_secret() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 24];
    ring::rand::SystemRandom::new().fill(&mut b).ok();
    hex::encode(b)
}

pub fn secret() -> String {
    let mut s = read_state();
    if s.secret.is_empty() {
        s.secret = new_secret();
        write_state(&s);
    }
    s.secret
}

fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn check_secret(s: &str) -> bool {
    same(s, &secret())
}

pub fn last_check() -> i64 {
    read_state().last_check
}

/// Starts the checks fresh: only what happens from now on is notified.
pub fn reset_check_state() {
    let mut s = read_state();
    s.last_check = prefs::now_s();
    s.seen.clear();
    write_state(&s);
}

/// A detection that later becomes an alert notifies once more, as an alert.
fn key_of(r: &frigate::Review) -> String {
    if r.is_alert() { format!("{}#a", r.id) } else { r.id.clone() }
}

/// The review id a push carries, if any: Frigate's frigate/reviews message ({"type":"new","after":{"id":…}}),
/// {"id":…}, {"review_id":…} or a bare id. Anything else is fine too: a push is only a wake-up call.
pub fn hint_from(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.len() > 64_000 {
        return None;
    }
    let id = match serde_json::from_str::<Value>(t) {
        Ok(o) if o.is_object() => o.o("after").s("id").or_else(|| o.s("review_id")).or_else(|| o.s("id")),
        _ => (!t.contains(' ')).then(|| t.to_string()),
    }?;
    (id.len() <= 64 && id.chars().all(|c| c.is_alphanumeric() || ".-_".contains(c))).then_some(id)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    Off,
    Locked,
    Failed,
    /// Frigate refused the saved password just now (once: after that it isn't asked again).
    Refused,
}

static RUN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// One notification to show.
#[derive(Clone)]
pub struct Note {
    pub review: frigate::Review,
    pub picture: Option<Vec<u8>>,
    pub test: bool,
}

/// The review items that get a notification, of those the server lists as not reviewed: new since
/// `after` (or still going on and an alert by now), of a kind and camera the settings want, with at
/// least one label that isn't muted, and not told about before (`seen`).
fn wanted(items: Vec<frigate::Review>, p: &prefs::Prefs, seen: &BTreeMap<String, i64>, after: f64) -> Vec<frigate::Review> {
    items
        .into_iter()
        // Older ones only when they're still going on and have become an alert since.
        .filter(|r| r.start >= after || (r.is_alert() && (r.end.is_none() || seen.contains_key(&r.id))))
        .filter(|r| r.is_alert() || (p.notify_detections && r.severity == "detection"))
        .filter(|r| !p.muted_cameras.contains(&r.camera))
        .filter(|r| r.labels.is_empty() || r.labels.iter().any(|l| !p.muted_labels.contains(l)))
        .filter(|r| !seen.contains_key(&key_of(r)) && !(r.severity == "detection" && seen.contains_key(&format!("{}#a", r.id))))
        .collect()
}

/// One check of the server; the notifications to show.
pub async fn check(hint: Option<String>) -> (Outcome, Vec<Note>) {
    let _guard = RUN.lock().await;
    let p = prefs::load();
    if !p.notify_enabled || !session::configured() {
        return (Outcome::Off, vec![]);
    }
    // The login is sealed with the app lock and FrigateCtrl is locked: wait until it's unlocked.
    if session::login_sealed_away() {
        return (Outcome::Locked, vec![]);
    }
    // The keyring didn't answer before: asked again, and this check waits for the next one if it
    // still doesn't.
    if session::silent() && !session::load().await {
        return (Outcome::Failed, vec![]);
    }
    if session::login_sealed_away() {
        return (Outcome::Locked, vec![]);
    }
    // Refused before: nothing is sent, and it was said.
    if api().known_refused() {
        return (Outcome::Failed, vec![]);
    }
    let now = prefs::now_s();
    let mut st = read_state();
    let after = if st.last_check <= 0 { now - OVERLAP } else { (st.last_check - OVERLAP).max(now - MAX_LOOKBACK) };
    let mut items = match frigate::unreviewed_since(after as f64).await {
        Ok(l) => l,
        Err(e) => {
            tracing::info!("alert check failed: {e:#}");
            return (if api().known_refused() { Outcome::Refused } else { Outcome::Failed }, vec![]);
        }
    };
    // A push can name the review item: fetch it too, in case it isn't in the list yet.
    if let Some(h) = hint {
        if !items.iter().any(|r| r.id == h) {
            if let Some(r) = frigate::review(&h).await {
                if !r.reviewed {
                    items.push(r);
                }
            }
        }
    }
    let mut wanted = wanted(items, &p, &st.seen, after as f64);
    wanted.sort_by(|a, b| b.start.total_cmp(&a.start));
    let mut notes = vec![];
    // With the app lock on and FrigateCtrl locked, no camera picture is fetched or shown.
    let app_locked = lock::enabled() && !lock::is_open();
    for r in wanted {
        if !p.is_snoozed(&r.camera) && notes.len() < MAX_POSTS {
            let picture = if app_locked { None } else { picture_for(&r).await };
            notes.push(Note { review: r.clone(), picture, test: false });
        }
        st.seen.insert(key_of(&r), r.start as i64);
    }
    // Two days is far longer than any review item stays new.
    let mut kept: Vec<(String, i64)> = st.seen.iter().filter(|(_, s)| now - **s < 2 * 86_400).map(|(k, v)| (k.clone(), *v)).collect();
    kept.sort_by(|a, b| b.1.cmp(&a.1));
    kept.truncate(500);
    st.seen = kept.into_iter().collect();
    st.last_check = now;
    write_state(&st);
    tracing::info!("alert check: {} new", notes.len());
    (Outcome::Done, notes)
}

/// The picture for a review item: the tracked object's snapshot, else the review thumbnail.
async fn picture_for(r: &frigate::Review) -> Option<Vec<u8>> {
    let mut urls = vec![];
    if let Some(d) = r.detections.first().filter(|d| frigate::id_ok(d)) {
        urls.push(frigate::event_snapshot(d, 720));
    }
    if let Some(p) = &r.thumb_path {
        urls.push(p.clone());
    }
    for u in urls {
        if let Some(b) = api().bytes(&u).await {
            if let Some(png) = crate::media::webp::to_texture_bytes(&b) {
                return Some(png);
            }
        }
    }
    None
}

// ---------- showing them ----------

thread_local! {
    static POSTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static LISTENERS: RefCell<Vec<std::rc::Rc<dyn Fn()>>> = const { RefCell::new(Vec::new()) };
    static TIMER: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    static PUSH: RefCell<Option<rt::TaskGuard>> = const { RefCell::new(None) };
    static PUSH_STATE: std::cell::Cell<PushStatus> = const { std::cell::Cell::new(PushStatus::Off) };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PushStatus {
    Off,
    Connecting,
    Connected,
    Unavailable,
}

pub fn push_status() -> PushStatus {
    if ntfyctrl::in_use() {
        // NtfyCtrl holds the stream: its state, in the same words.
        let p = prefs::load();
        let Some((server, topic)) = p.push_endpoint.as_deref().and_then(ntfyctrl::split_endpoint).filter(|_| p.notify_enabled && p.notify_push) else { return PushStatus::Off };
        return match ntfyctrl::stream_state(&server, &topic).as_deref() {
            Some("connected") => PushStatus::Connected,
            Some("waiting") | Some("failed") => PushStatus::Unavailable,
            _ => PushStatus::Connecting,
        };
    }
    PUSH_STATE.with(|p| p.get())
}

/// Runs `f` after every check (the hero card's count).
pub fn on_checked(f: impl Fn() + 'static) {
    LISTENERS.with(|l| l.borrow_mut().push(std::rc::Rc::new(f)));
}

fn checked() {
    // A copy: a listener may add another (a page built anew) while they run.
    let list = LISTENERS.with(|l| l.borrow().clone());
    list.iter().for_each(|f| f());
}

fn app() -> Option<gio::Application> {
    gio::Application::default()
}

fn labels_text(r: &frigate::Review) -> String {
    let sep = t(" · ");
    let s = r.labels.iter().take(6).map(|l| l.replace('_', " ").chars().take(30).collect::<String>()).collect::<Vec<_>>().join(sep);
    if s.is_empty() {
        return if r.is_alert() { t("Alert").into() } else { t("Detection").into() };
    }
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn time_text(t0: f64) -> String {
    glib::DateTime::from_unix_local(t0 as i64).ok().and_then(|d| d.format("%H:%M").ok()).map(|s| s.to_string()).unwrap_or_default()
}

pub fn notification_id(review: &str) -> String {
    format!("review-{review}")
}

/// Posts one notification for a review item.
pub fn post(n: &Note) {
    let Some(app) = app() else { return };
    let r = &n.review;
    let p = prefs::load();
    let cam = session::pretty(&r.camera);
    let title = f("{a0} · {a1}", &[("a0", &labels_text(r) as &dyn std::fmt::Display), ("a1", &cam as &dyn std::fmt::Display)]);
    let text = if n.test { t("Test notification from FrigateCtrl").to_string() } else { f("{a0} at {a1}", &[("a0", &cam as &dyn std::fmt::Display), ("a1", &time_text(r.start) as &dyn std::fmt::Display)]) };
    let mut notif = ntfyctrl::Note::new(&title);
    notif.set_body(Some(&text));
    let secret = secret();
    notif.set_default_action_and_target_value("app.open-review", Some(&(r.camera.clone(), r.start, r.id.clone(), secret.clone()).to_variant()));
    // The snapshot goes to the notification server as a file (private to you, removed with the
    // notification and at the latest a day later): Phosh shows pictures from a path.
    match n.picture.as_ref().and_then(|pic| picture_file(&r.id, pic)) {
        Some(path) => notif.set_icon(&gio::FileIcon::new(&gio::File::for_path(path))),
        None => notif.set_icon(&gio::ThemedIcon::new(crate::APP_ID)),
    }
    notif.set_category(Some(if r.is_alert() { "x-frigatectrl.alert" } else { "x-frigatectrl.detection" }));
    // Quiet hours: alerts still arrive, without sound or vibration.
    notif.set_priority(if p.in_quiet_hours() {
        gio::NotificationPriority::Low
    } else if r.is_alert() {
        gio::NotificationPriority::High
    } else {
        gio::NotificationPriority::Normal
    });
    if !n.test {
        let target = (r.camera.clone(), r.id.clone(), secret).to_variant();
        notif.add_button_with_target_value(t("Mark reviewed"), "app.mark-reviewed", Some(&target));
        notif.add_button_with_target_value(t("Snooze 1 h"), "app.snooze-camera", Some(&target));
    }
    let id = notification_id(&r.id);
    ntfyctrl::send(&app, Some(&id), &notif);
    POSTED.with(|p| {
        let mut p = p.borrow_mut();
        if !p.contains(&id) {
            p.push(id);
        }
    });
}

/// Somebody is looking: the window is in front, or was opened just now.
fn looked_at() -> bool {
    let Some(w) = crate::ui::window::Window::current() else { return false };
    w.widget().is_active() || SHOWN.with(|s| s.get()).is_some_and(|t| t.elapsed().as_secs() < 15)
}

thread_local! {
    static SHOWN: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// The window is being shown.
pub fn window_shown() {
    SHOWN.with(|s| s.set(Some(std::time::Instant::now())));
}

/// Said once per refusal: from now on nothing is asked, so no alerts arrive.
fn post_refused() {
    // (The page says so itself.)
    if looked_at() {
        return;
    }
    let Some(app) = app() else { return };
    let mut n = ntfyctrl::Note::new(t("Can't log in to Frigate"));
    n.set_body(Some(t("Your server refused the saved password, so no alerts arrive. Open FrigateCtrl to log in again.")));
    n.set_icon(&gio::ThemedIcon::new(crate::APP_ID));
    ntfyctrl::send(&app, Some("refused"), &n);
}

/// The window is open: it says so itself.
pub fn withdraw_refused() {
    if let Some(app) = app() {
        ntfyctrl::withdraw(&app, "refused");
    }
}

fn pictures_dir() -> PathBuf {
    prefs::cache_dir().join("notify")
}

fn picture_file(review: &str, pic: &[u8]) -> Option<PathBuf> {
    let dir = pictures_dir();
    std::fs::create_dir_all(&dir).ok()?;
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let name: String = review.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.').collect();
    let path = dir.join(format!("{name}.img"));
    std::fs::write(&path, pic).ok()?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    Some(path)
}

/// Notification pictures older than a day go (all of them on logout, or with `all`).
pub fn clean_pictures(all: bool) {
    let Ok(rd) = std::fs::read_dir(pictures_dir()) else { return };
    for e in rd.flatten() {
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).map(|d| d.as_secs() > 86400).unwrap_or(true);
        if all || old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A short message in place of a notification, gone after a few seconds.
fn note(id: &str, text: &str) {
    let Some(app) = app() else { return };
    let mut n = ntfyctrl::Note::new("FrigateCtrl");
    n.set_body(Some(text));
    n.set_icon(&gio::ThemedIcon::new(crate::APP_ID));
    n.set_priority(gio::NotificationPriority::Low);
    ntfyctrl::send(&app, Some(id), &n);
    let id = id.to_string();
    // Kept running until it's gone again (a process woken by NtfyCtrl would end sooner).
    let hold = app.hold();
    glib::timeout_add_seconds_local_once(6, move || {
        if let Some(app) = gio::Application::default() {
            ntfyctrl::withdraw(&app, &id);
        }
        drop(hold);
    });
}

pub fn withdraw(review: &str) {
    if let Some(app) = app() {
        ntfyctrl::withdraw(&app, &notification_id(review));
    }
    let name: String = review.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.').collect();
    let _ = std::fs::remove_file(pictures_dir().join(format!("{name}.img")));
}

fn review_id_ok(id: &str) -> bool {
    id.len() <= 64 && !id.is_empty() && id.chars().all(|c| c.is_alphanumeric() || ".-_".contains(c))
}

/// "Mark reviewed" on a notification: tells Frigate and removes the notification.
pub fn mark_reviewed(camera: String, review: String, secret_in: String) {
    let _ = camera;
    if !check_secret(&secret_in) || !review_id_ok(&review) {
        return;
    }
    // Kept running while Frigate is asked (a process NtfyCtrl started for the tap ends soon).
    let hold = app().map(|a| a.hold());
    rt::spawn_local(async move {
        let _hold = hold;
        if crate::ui::window::Window::current().is_none() {
            rt::run(session::load()).await;
        }
        if session::login_sealed_away() {
            note(&notification_id(&review), t("Unlock FrigateCtrl first to mark this reviewed"));
            return;
        }
        let id = review.clone();
        let ok = rt::run(async move { tokio::time::timeout(std::time::Duration::from_secs(8), frigate::set_reviewed(vec![id], true)).await.map(|r| r.is_ok()).unwrap_or(false) }).await;
        if ok {
            withdraw(&review);
        } else {
            note(&notification_id(&review), t("Couldn't mark it reviewed. Frigate didn't answer."));
        }
        checked();
    });
}

/// "Snooze 1 h": no notifications from that camera for an hour, on this phone only.
pub fn snooze(camera: String, review: String, secret_in: String) {
    if !check_secret(&secret_in) || !review_id_ok(&review) || !prefs::camera_name_ok(&camera) {
        return;
    }
    // With the app lock on, silencing a camera needs FrigateCtrl unlocked too.
    if lock::enabled() && (!lock::is_open() || crate::ui::lock::is_locked()) {
        note(&notification_id(&review), t("Unlock FrigateCtrl first to snooze this camera"));
        return;
    }
    let until = prefs::now_s() + prefs::SNOOZE_S;
    let (_, saved) = prefs::change(|p| {
        let now = prefs::now_s();
        p.snoozed.retain(|_, u| *u > now);
        p.snoozed.insert(camera.clone(), until);
    });
    if !saved {
        note(&notification_id(&review), t("This couldn't be saved. Is this phone's storage full?"));
        return;
    }
    withdraw(&review);
    note(&format!("snooze-{camera}"), &f("No notifications from {a0} for an hour", &[("a0", &session::pretty(&camera) as &dyn std::fmt::Display)]));
}

/// Runs a check now and shows what it found.
pub fn check_now(hint: Option<String>) {
    rt::spawn_local(async move {
        let (outcome, notes) = rt::run(check(hint)).await;
        if outcome == Outcome::Refused {
            post_refused();
        }
        for n in &notes {
            post(n);
        }
        checked();
    });
}

/// A notification like a real one, with the latest picture of a camera when it can be fetched.
pub fn send_test(camera: Option<String>) {
    rt::spawn_local(async move {
        let cam = camera.clone().unwrap_or_else(|| "camera".into());
        let pic = match camera {
            Some(c) => rt::run(async move { api().bytes(&frigate::latest_jpg(&c, 720)).await.and_then(|b| crate::media::webp::to_texture_bytes(&b)) }).await,
            None => None,
        };
        let r = frigate::Review { id: format!("test-{}", prefs::now_s()), camera: cam, start: prefs::now_s() as f64, end: None, severity: "alert".into(), labels: vec!["person".into()], thumb_path: None, reviewed: false, detections: vec![] };
        let locked = lock::enabled() && !lock::is_open();
        post(&Note { review: r, picture: if locked { None } else { pic }, test: true });
    });
}

/// (Re)starts the background checks and the push connection to match the settings.
pub fn schedule() {
    let p = prefs::load();
    TIMER.with(|t| {
        if let Some(id) = { let v = t.borrow_mut().take(); v } {
            id.remove();
        }
    });
    let on = p.notify_enabled && session::configured();
    if !p.run_in_background {
        // "Run in the background" off: checks only while FrigateCtrl is open; nothing starts it.
        ntfyctrl::unregister();
        prefs::set_autostart(false);
    } else if ntfyctrl::in_use() {
        // NtfyCtrl listens and keeps the time; FrigateCtrl only checks when it's woken.
        prefs::set_autostart(false);
        start_push(false);
        ntfyctrl::register(&registration(&p, on));
        return;
    } else {
        ntfyctrl::unregister();
        prefs::set_autostart(on);
    }
    if on {
        let every = p.notify_interval.max(15);
        let id = glib::timeout_add_seconds_local(every * 60, || {
            check_now(None);
            glib::ControlFlow::Continue
        });
        TIMER.with(|t| t.replace(Some(id)));
    }
    start_push(on && p.notify_push);
}

/// What NtfyCtrl does for FrigateCtrl: the push topic and the check interval (as `schedule`).
fn registration(p: &prefs::Prefs, on: bool) -> ntfyctrl::Registration {
    let topics = if p.notify_push { p.push_endpoint.as_deref().and_then(ntfyctrl::split_endpoint).into_iter().collect() } else { vec![] };
    ntfyctrl::Registration {
        name: "FrigateCtrl",
        enabled: on,
        topics,
        check_every_min: p.notify_interval.max(15),
        // At login FrigateCtrl checked as soon as it had started.
        first_check_after_s: 20,
        extra_checks: vec![],
        push_min_gap_s: 0,
        resident: false,
        background_args: vec![],
        categories: vec![
            ("alerts".into(), t("Alert").into(), true),
            ("detections".into(), t("Detection").into(), p.notify_detections),
        ],
        settings_action: String::new(),
    }
}

/// NtfyCtrl woke FrigateCtrl: a push on its topic (only a wake-up call, as from its own stream) or
/// a background check. The check and its notifications are FrigateCtrl's own, as always.
pub fn on_wake(trigger: ntfyctrl::Trigger, work: ntfyctrl::Work) {
    let hint = match &trigger {
        ntfyctrl::Trigger::Push { message, .. } => {
            let p = prefs::update(|p| p.push_last = prefs::now_s());
            if !p.notify_enabled || !p.notify_push {
                return;
            }
            hint_from(message)
        }
        ntfyctrl::Trigger::Check | ntfyctrl::Trigger::CheckKind(_) => None,
    };
    rt::spawn_local(async move {
        // Woken without a window (service mode): the login isn't loaded yet (the window loads it).
        if crate::ui::window::Window::current().is_none() {
            rt::run(session::load()).await;
        }
        if session::configured() {
            let (outcome, notes) = rt::run(check(hint)).await;
            if outcome == Outcome::Refused {
                post_refused();
            }
            for n in &notes {
                post(n);
            }
            checked();
        }
        work.finish();
    });
}

/// Logging out: checks stop, shown alerts and what was seen go.
pub fn sign_out() {
    TIMER.with(|t| {
        if let Some(id) = { let v = t.borrow_mut().take(); v } {
            id.remove();
        }
    });
    start_push(false);
    if let Some(app) = app() {
        POSTED.with(|p| {
            for id in p.borrow().iter() {
                ntfyctrl::withdraw(&app, id);
            }
            p.borrow_mut().clear();
        });
    }
    write_state(&State::default());
    prefs::set_autostart(false);
    clean_pictures(true);
}

// ---------- ntfy ----------

/// A new push address: an unguessable topic on the chosen ntfy server.
pub fn new_endpoint(server: &str) -> String {
    let alphabet = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut b = [0u8; 24];
    use ring::rand::SecureRandom;
    ring::rand::SystemRandom::new().fill(&mut b).ok();
    let topic: String = b.iter().map(|x| alphabet[*x as usize % alphabet.len()] as char).collect();
    format!("{}/frigatectrl{topic}", server.trim().trim_end_matches('/'))
}

enum PushMsg {
    Connected,
    Down,
    Message(String),
}

/// Follows the ntfy topic, for as long as somebody asks.
async fn listen(endpoint: &str, tx: &async_channel::Sender<PushMsg>) {
    let mut backoff = 5u64;
    loop {
        let url = format!("{endpoint}/json");
        let c = crate::api::other_client(endpoint.starts_with("https://"));
        let ok = match c.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => {
                let _ = tx.send(PushMsg::Connected).await;
                backoff = 5;
                use futures_util::StreamExt;
                let mut stream = resp.bytes_stream();
                let mut buf = Vec::new();
                // ntfy sends a keepalive every 45 s; silence for longer means a dead link.
                while let Ok(Some(Ok(chunk))) = tokio::time::timeout(std::time::Duration::from_secs(120), stream.next()).await {
                    buf.extend_from_slice(&chunk);
                    while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = buf.drain(..=nl).collect();
                        if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                            if v.s("event").as_deref() == Some("message") {
                                let _ = tx.send(PushMsg::Message(v.s("message").unwrap_or_default())).await;
                            }
                        }
                    }
                    if buf.len() > 128 * 1024 {
                        buf.clear();
                    }
                }
                true
            }
            _ => false,
        };
        if !ok {
            let _ = tx.send(PushMsg::Down).await;
            backoff = (backoff * 2).min(300);
        }
        tokio::time::sleep(std::time::Duration::from_secs(backoff)).await;
    }
}

/// What the topic says; its connection goes when nobody listens any more (turned off, or another address).
fn follow(endpoint: String) -> async_channel::Receiver<PushMsg> {
    let (tx, rx) = async_channel::unbounded::<PushMsg>();
    rt::rt().spawn(async move {
        tokio::select! {
            _ = listen(&endpoint, &tx) => {}
            _ = tx.closed() => {}
        }
    });
    rx
}

fn start_push(on: bool) {
    PUSH.with(|p| p.replace(None));
    let endpoint = prefs::load().push_endpoint;
    let (true, Some(endpoint)) = (on, endpoint) else {
        PUSH_STATE.with(|p| p.set(PushStatus::Off));
        return;
    };
    PUSH_STATE.with(|p| p.set(PushStatus::Connecting));
    let guard = rt::forward(
        move || follow(endpoint),
        |m| match m {
            PushMsg::Connected => PUSH_STATE.with(|p| p.set(PushStatus::Connected)),
            PushMsg::Down => PUSH_STATE.with(|p| p.set(PushStatus::Unavailable)),
            PushMsg::Message(text) => {
                PUSH_STATE.with(|p| p.set(PushStatus::Connected));
                let p = prefs::update(|p| p.push_last = prefs::now_s());
                if !session::configured() || !p.notify_enabled || !p.notify_push {
                    return;
                }
                check_now(hint_from(&text));
            }
        },
    );
    PUSH.with(|p| p.replace(Some(guard)));
}

/// Posts a test to the push address, like a forwarder will. True when the ntfy server took it.
pub async fn send_test_push(endpoint: String) -> bool {
    let c = crate::api::other_client(endpoint.starts_with("https://"));
    matches!(c.post(&endpoint).body("{\"type\":\"test\"}").send().await, Ok(r) if r.status().is_success())
}

#[cfg(test)]
mod tests {
    use super::hint_from;

    #[test]
    fn hints() {
        assert_eq!(hint_from(r#"{"type":"new","after":{"id":"1718000000.1-abc"}}"#).as_deref(), Some("1718000000.1-abc"));
        assert_eq!(hint_from(r#"{"review_id":"x1"}"#).as_deref(), Some("x1"));
        assert_eq!(hint_from("abc-1.2").as_deref(), Some("abc-1.2"));
        assert_eq!(hint_from("hello there"), None);
        assert_eq!(hint_from(r#"{"id":"../etc"}"#), None);
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    fn item(id: &str, camera: &str, severity: &str, labels: &[&str], start: f64, end: Option<f64>) -> frigate::Review {
        frigate::Review { id: id.into(), camera: camera.into(), start, end, severity: severity.into(), labels: labels.iter().map(|l| l.to_string()).collect(), thumb_path: None, reviewed: false, detections: vec![] }
    }

    fn ids(v: Vec<frigate::Review>) -> Vec<String> {
        v.into_iter().map(|r| r.id).collect()
    }

    #[test]
    fn kinds_cameras_and_labels() {
        let list = || {
            vec![
                item("a", "door", "alert", &["person"], 1000.0, None),
                item("b", "door", "detection", &["cat"], 1001.0, Some(1010.0)),
                item("c", "garden", "alert", &["dog"], 1002.0, None),
                item("d", "garage", "alert", &["car", "person"], 1003.0, None),
                item("e", "door", "alert", &[], 1004.0, None),
                item("f", "door", "significant_motion", &["person"], 1005.0, None),
            ]
        };
        let seen = BTreeMap::new();
        let mut p = prefs::Prefs::default();
        // Out of the box: alerts only.
        assert_eq!(ids(wanted(list(), &p, &seen, 900.0)), ["a", "c", "d", "e"]);
        // Detections too, when asked; any other kind never.
        p.notify_detections = true;
        assert_eq!(ids(wanted(list(), &p, &seen, 900.0)), ["a", "b", "c", "d", "e"]);
        // A muted camera says nothing.
        p.muted_cameras.insert("garden".into());
        assert_eq!(ids(wanted(list(), &p, &seen, 900.0)), ["a", "b", "d", "e"]);
        // A muted label silences an item only when every label on it is muted; one without labels stays.
        p.muted_labels.insert("person".into());
        assert_eq!(ids(wanted(list(), &p, &seen, 900.0)), ["b", "d", "e"]);
        p.muted_labels.insert("car".into());
        p.muted_labels.insert("cat".into());
        assert_eq!(ids(wanted(list(), &p, &seen, 900.0)), ["e"]);
    }

    #[test]
    fn told_once_and_again_when_it_becomes_an_alert() {
        let mut p = prefs::Prefs::default();
        p.notify_detections = true;
        let mut seen = BTreeMap::new();
        let det = item("x", "door", "detection", &["person"], 1000.0, None);
        assert_eq!(ids(wanted(vec![det.clone()], &p, &seen, 900.0)), ["x"]);
        seen.insert(key_of(&det), 1000);
        assert!(wanted(vec![det.clone()], &p, &seen, 900.0).is_empty());
        // The same item, now an alert: once more, also when it started before this check's window.
        let alert = item("x", "door", "alert", &["person"], 1000.0, Some(1100.0));
        assert_eq!(ids(wanted(vec![alert.clone()], &p, &seen, 1050.0)), ["x"]);
        seen.insert(key_of(&alert), 1000);
        assert!(wanted(vec![alert], &p, &seen, 1050.0).is_empty());
        // And never back to a detection notification after the alert was told.
        assert!(wanted(vec![det], &p, &seen, 900.0).is_empty());
    }

    #[test]
    fn older_items() {
        let p = prefs::Prefs::default();
        let seen = BTreeMap::new();
        // Before the window: an alert that is still going on counts, a finished one doesn't.
        let going = item("g", "door", "alert", &["person"], 500.0, None);
        let over = item("o", "door", "alert", &["person"], 500.0, Some(600.0));
        assert_eq!(ids(wanted(vec![going, over], &p, &seen, 900.0)), ["g"]);
    }

    #[test]
    fn snoozes_run_out() {
        let mut p = prefs::Prefs::default();
        p.snoozed.insert("door".into(), prefs::now_s() + 600);
        p.snoozed.insert("garden".into(), prefs::now_s() - 1);
        assert!(p.is_snoozed("door") && !p.is_snoozed("garden") && !p.is_snoozed("garage"));
        assert_eq!(p.active_snoozes().len(), 1);
    }
}

#[cfg(test)]
mod push_tests {
    use std::io::{Read, Write};
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_connection_goes_when_push_is_turned_off() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let rx = follow(format!("http://{}/topic", l.local_addr().unwrap()));
        let (mut c, _) = l.accept().unwrap();
        c.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let mut b = [0u8; 4096];
        assert!(c.read(&mut b).unwrap() > 0);
        c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\n\r\n{\"event\":\"message\",\"message\":\"hello\"}\n").unwrap();
        assert!(matches!(rx.recv_blocking(), Ok(PushMsg::Connected)));
        assert!(matches!(rx.recv_blocking(), Ok(PushMsg::Message(m)) if m == "hello"));
        drop(rx);
        // (Closed, not still open after a minute.)
        assert!(matches!(c.read(&mut b), Ok(0) | Err(_)) && c.peek(&mut b).is_ok_and(|n| n == 0));
    }
}
