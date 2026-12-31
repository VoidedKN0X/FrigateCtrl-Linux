// SPDX-License-Identifier: GPL-3.0-only
//! Settings (SettingsScreen.kt), opened from the You page: appearance, notifications, privacy and
//! security (the app lock), the camera grid, live view, History, and backing up the settings.

use adw::prelude::*;
use gtk::{gio, glib};

use crate::data::{backup, fprint, lock, prefs};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::lock::PinRequest;
use crate::ui::util;
use crate::ui::window::Window;

/// The page anew, where it was scrolled to. In one go: a page that goes and one that comes at the same time
/// left the page before it on the screen.
fn rebuild(win: &Window) {
    rebuild_top(win, "settings", page);
}

/// Builds the page on top again, where it is, if it is the one named [tag].
pub fn rebuild_top(win: &Window, tag: &'static str, page: fn(&Window) -> adw::NavigationPage) {
    let w = win.clone();
    glib::idle_add_local_once(move || {
        let mut pages: Vec<adw::NavigationPage> = w.nav().navigation_stack().iter::<adw::NavigationPage>().flatten().collect();
        let Some(old) = pages.pop_if(|p| p.tag().as_deref() == Some(tag)) else { return };
        // (Two pages with one name: the new one could be refused, and the page under this one shows.)
        old.set_tag(None);
        let at = scroller(old.upcast_ref()).map(|s| s.vadjustment().value());
        let new = page(&w);
        pages.push(new.clone());
        w.nav().replace(&pages);
        crate::ui::release::removed(&old);
        if let (Some(at), Some(s)) = (at, scroller(new.upcast_ref())) {
            glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
                let a = s.vadjustment();
                a.set_value(at);
                if a.value() + 1.0 >= at {
                    return;
                }
                // Rows that come from the server are still missing: there again once they make the page long enough.
                let (id, was) = (std::rc::Rc::new(std::cell::RefCell::new(None::<glib::SignalHandlerId>)), a.value());
                let id2 = id.clone();
                let h = a.connect_changed(move |a| {
                    let moved = (a.value() - was).abs() > 1.0;
                    if !moved && a.upper() - a.page_size() + 1.0 < at {
                        return;
                    }
                    if let Some(h) = id2.take() {
                        a.disconnect(h);
                    }
                    if !moved {
                        let a = a.clone();
                        glib::idle_add_local_once(move || a.set_value(at));
                    }
                });
                id.replace(Some(h));
            });
        }
    });
}

fn scroller(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    if let Some(s) = w.downcast_ref::<gtk::ScrolledWindow>() {
        return Some(s.clone());
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        if let Some(s) = scroller(&x) {
            return Some(s);
        }
        c = x.next_sibling();
    }
    None
}

fn footer(text: &str) -> gtk::Label {
    let l = util::label(text, &["caption", "dim-label"]);
    util::margins(&l, 0, 12, 0);
    l
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let p = prefs::load();
    let col = util::vbox(18);
    util::margins(&col, 12, 16, 40);
    // Appearance.
    let g = util::group(Some(t("Appearance")));
    let keys = ["system", "light", "dark", "black"];
    let cur = keys.iter().position(|k| *k == p.theme).unwrap_or(0) as u32;
    g.add(&util::choice_row(Some("weather-clear-night-symbolic"), t("Theme"), &[t("System"), t("Light"), t("Dark"), t("Black")], cur, move |i| {
        let k = keys[i as usize];
        prefs::update(|p| p.theme = k.into());
        crate::theme::apply(k);
    }));
    col.append(&g);
    // Notifications.
    let g = util::group(Some(t("Notifications")));
    let w = win.clone();
    g.add(&util::nav_row(Some("frigate-bell-symbolic"), t("Notifications"), Some(if p.notify_enabled { t("On · new alerts with their snapshot") } else { t("Off · get a notification with the snapshot for new alerts") }), move || w.push(&crate::ui::notifications::page(&w))));
    col.append(&g);
    // Privacy and security.
    let b = util::vbox(8);
    let g = util::group(Some(t("Privacy and security")));
    let lock_on = lock::enabled();
    let w = win.clone();
    g.add(&util::switch_row(Some("system-lock-screen-symbolic"), t("App lock"), Some(t("Ask for an app PIN (and optionally your fingerprint) when opening FrigateCtrl. While locked, your login stays encrypted with the PIN, and no camera is shown or streamed.")), lock_on, move |on| {
        if on == lock::enabled() {
            return;
        }
        let w2 = w.clone();
        crate::ui::lock::request(&w, if on { PinRequest::Enable } else { PinRequest::Disable }, move |_| rebuild(&w2));
    }));
    if lock_on {
        let w = win.clone();
        g.add(&util::nav_row(Some("dialog-password-symbolic"), t("Change app PIN"), Some(&f("At least {a0} digits, separate from your phone's PIN", &[("a0", &lock::PIN_MIN as &dyn std::fmt::Display)])), move || {
            crate::ui::lock::request(&w, PinRequest::Change, |_| {});
        }));
        let w = win.clone();
        let fp = util::switch_row(Some("frigate-fingerprint-symbolic"), t("Unlock with fingerprint"), Some(t("Only strong biometrics such as your fingerprint, checked by the phone's secure hardware. The PIN is still needed after a restart and every 72 hours.")), lock::bio_enabled(), move |on| {
            if on == lock::bio_enabled() {
                return;
            }
            if !on {
                rt::spawn_local(async move {
                    rt::run(lock::disable_bio()).await;
                    if let Some(w) = Window::current() {
                        rebuild(&w);
                    }
                });
                return;
            }
            // The PIN first: only who knows it decides that a finger opens the app.
            let w2 = w.clone();
            crate::ui::lock::request(&w, PinRequest::Fingerprint, move |right| {
                if !right {
                    return rebuild(&w2);
                }
                let (at, stays) = (lock::locks(), crate::ui::lock::page_stays(&w2));
                util::toast(t("Touch the fingerprint sensor"));
                rt::spawn_local(async move {
                    let Some(front) = Window::current().map(|w| w.widget().clone()) else { return };
                    let matched = fprint::ask(None, || lock::locks() == at && front.is_active() && stays()).await == fprint::Answer::Match;
                    let fingers = if matched { fprint::fingers().await } else { None };
                    let ok = lock::locks() == at && rt::run(lock::enable_bio(fingers)).await;
                    if !ok && lock::locks() == at {
                        util::toast(t("Couldn't set up fingerprint unlock"));
                    }
                    if let Some(w) = Window::current() {
                        rebuild(&w);
                    }
                });
            });
        });
        let fp2 = fp.clone();
        rt::spawn_local(async move {
            if !fprint::available().await && !lock::bio_enabled() {
                fp2.set_sensitive(false);
                fp2.set_subtitle(t("Set up a fingerprint on this phone first"));
            }
        });
        g.add(&fp);
        let labels: Vec<&str> = prefs::LOCK_AGAIN.iter().map(|x| t(x.1)).collect();
        let cur = prefs::LOCK_AGAIN.iter().position(|x| x.0 == p.lock_after).unwrap_or(0) as u32;
        g.add(&util::choice_row(Some("alarm-symbolic"), t("Lock again"), &labels, cur, |i| {
            prefs::update(|p| p.lock_after = prefs::LOCK_AGAIN[i as usize].0);
        }));
    }
    // As on Android, the look's two switches sit at the end of this group.
    g.add(&util::switch_row(Some("applications-graphics-symbolic"), t("Colour from wallpaper"), Some(t("Use your wallpaper's colour as the accent instead of this app's own")), p.wallpaper_colour, |on| {
        let p = prefs::update(|p| p.wallpaper_colour = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    g.add(&util::switch_row(Some("view-dual-symbolic"), t("Reduce transparency"), Some(t("Solid panels instead of glass, nothing blurred")), p.reduce_transparency, |on| {
        let p = prefs::update(|p| p.reduce_transparency = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    b.append(&g);
    b.append(&footer(t("FrigateCtrl has no analytics or tracking. It only talks to your own Frigate server and, for two-way talk, the STUN and TURN servers in its settings. With push through ntfy on, it also connects to the ntfy server you chose.")));
    col.append(&b);
    // Cameras.
    let g = util::group(Some(t("Cameras")));
    g.add(&util::choice_row(Some("view-grid-symbolic"), t("Grid columns"), &[t("Auto"), "1", "2", "3"], p.grid_columns.min(3), |i| {
        prefs::update(|p| p.grid_columns = i);
        if let Some(w) = Window::current() {
            w.refresh_all();
        }
    }));
    let refresh = [0u32, 2, 4, 10];
    g.add(&util::choice_row(Some("view-refresh-symbolic"), t("Thumbnail refresh"), &[t("Off"), "2 s", "4 s", "10 s"], refresh.iter().position(|x| *x == p.thumb_refresh).unwrap_or(2) as u32, move |i| {
        prefs::update(|p| p.thumb_refresh = refresh[i as usize]);
        if let Some(w) = Window::current() {
            w.refresh_all();
        }
    }));
    g.add(&util::switch_row(Some("frigate-videocam-off-symbolic"), t("Show disabled cameras"), None, p.show_disabled, |on| {
        prefs::update(|p| p.show_disabled = on);
        if let Some(w) = Window::current() {
            w.refresh_all();
        }
    }));
    col.append(&g);
    // Live view.
    let g = util::group(Some(t("Live view")));
    g.add(&util::switch_row(Some("frigate-hq-symbolic"), t("Prefer sub stream"), Some(t("Lower quality, loads faster on mobile data")), p.prefer_sub, |on| {
        prefs::update(|p| p.prefer_sub = on);
    }));
    g.add(&util::switch_row(Some("audio-volume-muted-symbolic"), t("Start muted"), None, p.start_muted, |on| {
        prefs::update(|p| p.start_muted = on);
    }));
    g.add(&util::switch_row(Some("display-brightness-symbolic"), t("Keep screen on"), Some(t("While watching live or history")), p.keep_awake, |on| {
        prefs::update(|p| p.keep_awake = on);
    }));
    col.append(&g);
    // History.
    let g = util::group(Some(t("History")));
    let spans = [5u32, 15, 60, 360];
    g.add(&util::choice_row(Some("document-open-recent-symbolic"), t("Timeline span when opened"), &["5 min", "15 min", "1 h", "6 h"], spans.iter().position(|x| *x == p.timeline_minutes).unwrap_or(1) as u32, move |i| {
        prefs::update(|p| p.timeline_minutes = spans[i as usize]);
    }));
    let pre = [0u32, 3, 5, 10];
    g.add(&util::choice_row(Some("media-skip-backward-symbolic"), t("Start events early by"), &["0 s", "3 s", "5 s", "10 s"], pre.iter().position(|x| *x == p.event_preroll).unwrap_or(1) as u32, move |i| {
        prefs::update(|p| p.event_preroll = pre[i as usize]);
    }));
    g.add(&util::switch_row(Some("frigate-vibration-symbolic"), t("Haptic ticks"), Some(t("Feel each time mark while scrubbing")), p.timeline_haptics, |on| {
        prefs::update(|p| p.timeline_haptics = on);
    }));
    col.append(&g);
    col.append(&backup_section(win));
    let (page, _) = util::page(t("Settings"), &util::scroll(&util::clamp(&col)));
    page.set_tag(Some("settings"));
    page
}

fn backup_section(win: &Window) -> gtk::Widget {
    let b = util::vbox(8);
    let g = util::group(Some(t("Back up and restore")));
    let w = win.clone();
    g.add(&util::nav_row(Some("document-save-symbolic"), t("Save settings to a file"), Some(t("Camera grid, live view, History and notification filters")), move || {
        let dlg = gtk::FileDialog::builder().initial_name("frigatectrl-settings.json").build();
        crate::ui::lock::expect_return();
        dlg.save(Some(w.widget()), gio::Cancellable::NONE, |r| {
            let Ok(file) = r else { return };
            let text = backup::to_json(&prefs::load());
            let ok = file.replace_contents(text.as_bytes(), None, false, gio::FileCreateFlags::REPLACE_DESTINATION, gio::Cancellable::NONE).is_ok();
            util::toast(if ok { t("Settings saved to the file") } else { t("Couldn't write the settings file") });
        });
    }));
    let w = win.clone();
    g.add(&util::nav_row(Some("document-open-symbolic"), t("Read settings from a file"), Some(t("Shows what would change and asks before replacing anything")), move || {
        let filter = gtk::FileFilter::new();
        filter.add_mime_type("application/json");
        filter.add_mime_type("text/plain");
        filter.add_suffix("json");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dlg = gtk::FileDialog::builder().filters(&filters).build();
        crate::ui::lock::expect_return();
        dlg.open(Some(w.widget()), gio::Cancellable::NONE, |r| {
            let Ok(file) = r else { return };
            // A settings file is tiny; anything bigger isn't one.
            let text = file.load_contents(gio::Cancellable::NONE).ok().filter(|(b, _)| b.len() <= backup::MAX_BYTES).and_then(|(b, _)| String::from_utf8(b.to_vec()).ok());
            let Some(parsed) = text.and_then(|t0| backup::parse(&t0)) else {
                util::toast(t("That isn't a FrigateCtrl settings file"));
                return;
            };
            let changes = backup::changes(&prefs::load(), &parsed);
            if changes.is_empty() {
                util::toast(t("Your settings are already the same as in that file"));
                return;
            }
            ask_restore(changes);
        });
    }));
    b.append(&g);
    b.append(&footer(t("The file holds FrigateCtrl's settings only: no server address, login, PIN or push address. Reading a file never turns off the app lock or a \"hide\" switch, and never changes notifications being on, certificates or plain HTTP.")));
    b.upcast()
}

fn value_text(key: &str, v: &backup::V) -> String {
    match v {
        backup::V::Bool(b) => if *b { t("on") } else { t("off") }.to_string(),
        backup::V::Set(s) if s.is_empty() => t("none").to_string(),
        backup::V::Set(s) => s.iter().cloned().collect::<Vec<_>>().join(", "),
        backup::V::Int(i) => match key {
            "grid_columns" if *i == 0 => t("Auto").to_string(),
            "notify_detections" => i.to_string(),
            _ => i.to_string(),
        },
    }
}

fn ask_restore(changes: Vec<(&'static str, backup::V, backup::V)>) {
    let mut lines = vec![t("Reading this file changes:").to_string()];
    for (k, old, new) in &changes {
        let label = backup::KEYS.iter().find(|x| x.0 == *k).map(|x| t(x.1)).unwrap_or(k);
        lines.push(f("• {a0}: {a1} → {a2}", &[("a0", &label as &dyn std::fmt::Display), ("a1", &value_text(k, old) as &dyn std::fmt::Display), ("a2", &value_text(k, new) as &dyn std::fmt::Display)]));
    }
    util::confirm(t("Replace these settings?"), Some(&lines.join("\n")), t("Replace"), false, move || {
        let mut p = prefs::load();
        backup::apply(&mut p, &changes);
        let ok = prefs::save(&p);
        // The background check follows the interval that may have changed.
        crate::notify::schedule();
        if ok {
            util::toast(t("Settings replaced"));
        }
        if let Some(w) = Window::current() {
            w.refresh_all();
            // (This page showed the old choices until it was opened again.)
            rebuild(&w);
        }
    });
}
