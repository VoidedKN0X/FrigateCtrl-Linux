// SPDX-License-Identifier: GPL-3.0-only
//! One camera live (CameraScreen.kt, PtzPanel.kt): the live view with sound, zoom and fullscreen,
//! the stream picker, Frigate's camera switches, PTZ (joystick, zoom, focus and presets), two-way
//! talk, and the way into History with the camera's new alerts on it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serde_json::Value;

use crate::api::{J, frigate};
use crate::data::{prefs, session, socket};
use crate::i18n::{f, t};
use crate::media::{live::Live, talk, zoom::Zoom};
use crate::rt;
use crate::ui::util;
use crate::ui::window::Window;

/// Settings Frigate lets you switch at runtime over its websocket: (feature, config key, title, description, icon).
const TOGGLES: [(&str, &str, &str, &str, &str); 6] = [
    ("enabled", "enabled", "Camera", "Turn the whole camera on or off in Frigate", "frigate-videocam-symbolic"),
    ("detect", "detect", "Object detection", "Look for people, cars and other objects", "frigate-center-focus-symbolic"),
    ("recordings", "record", "Recording", "Save recordings to disk", "media-record-symbolic"),
    ("snapshots", "snapshots", "Snapshots", "Save a picture of each detected object", "camera-photo-symbolic"),
    ("audio", "audio", "Audio detection", "Listen for sounds like barking or alarms", "audio-input-microphone-symbolic"),
    ("notifications", "notifications", "Notifications", "Frigate's own push notifications", "frigate-bell-symbolic"),
];

struct Screen {
    win: Window,
    camera: String,
    info: RefCell<Option<frigate::Camera>>,
    live: Live,
    zoom: Zoom,
    muted: Cell<bool>,
    picked: Cell<Option<usize>>,
    socket: RefCell<Option<socket::Socket>>,
    toggles: RefCell<HashMap<String, bool>>,
    toggle_listeners: RefCell<Vec<std::rc::Rc<dyn Fn()>>>,
    talk: RefCell<Option<talk::Talk>>,
    talk_state: RefCell<talk::TalkState>,
    fullscreen: Cell<bool>,
    toolbar: adw::ToolbarView,
    subtitle: gtk::Label,
    stream_button: gtk::MenuButton,
    mute_buttons: [gtk::Button; 2],
    fs_button: gtk::Button,
    zoom_chip: gtk::Button,
    talking_chip: gtk::Box,
    imm_buttons: gtk::Box,
    imm_talk: gtk::Button,
    dock: gtk::Box,
    dock_body: gtk::Box,
    history_badge: gtk::Label,
    talk_button: gtk::Button,
    frame: crate::ui::ratio::RatioBox,
    video_holder: gtk::Box,
    full_holder: gtk::Overlay,
    full_wrap: gtk::Overlay,
}

impl Screen {
    fn streams(&self) -> Vec<frigate::Stream> {
        self.info.borrow().as_ref().map(|i| i.streams.clone()).unwrap_or_default()
    }

    fn stream_index(&self) -> usize {
        let s = self.streams();
        match self.picked.get() {
            Some(i) if i < s.len() => i,
            _ if prefs::load().prefer_sub && s.len() > 1 => s.len() - 1,
            _ => 0,
        }
    }

    fn stream_name(&self) -> String {
        self.streams().get(self.stream_index()).map(|s| s.name.clone()).unwrap_or_else(|| self.camera.clone())
    }

    fn update_subtitle(&self) {
        let s = self.streams();
        let text = if s.len() > 1 { f("Live · {a0}", &[("a0", &s[self.stream_index()].label as &dyn std::fmt::Display)]) } else { t("Live").to_string() };
        self.subtitle.set_text(&text.to_uppercase());
        self.stream_button.set_visible(s.len() > 1);
    }

    fn update_mute(&self) {
        let m = self.muted.get();
        for b in &self.mute_buttons {
            b.set_icon_name(if m { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" });
            b.set_tooltip_text(Some(if m { t("Unmute") } else { t("Mute") }));
        }
    }

    fn set_immersive(&self, on: bool) {
        self.toolbar.set_reveal_top_bars(!on);
        self.dock.set_visible(!on);
        self.imm_buttons.set_visible(on);
        self.fs_button.set_visible(!on);
        // The same live view moves between the framed and the full-screen place: no new connection.
        let w: gtk::Widget = self.zoom.widget().clone().upcast();
        if on {
            if w.parent().as_ref() != Some(self.full_holder.upcast_ref()) {
                self.frame.set_child(None::<&gtk::Widget>);
                self.full_holder.set_child(Some(&w));
            }
            self.full_wrap.set_visible(true);
            self.video_holder.set_visible(false);
        } else {
            if w.parent().as_ref() != Some(self.frame.upcast_ref()) {
                self.full_holder.set_child(None::<&gtk::Widget>);
                self.frame.set_child(Some(&w));
            }
            self.full_wrap.set_visible(false);
            self.video_holder.set_visible(true);
        }
    }

    fn stop_talk(&self) {
        self.talk.replace(None);
        self.set_talk_state(talk::TalkState::Idle);
    }

    fn toggle_talk(self: &Rc<Self>) {
        let state = self.talk_state.borrow().clone();
        if matches!(state, talk::TalkState::Talking | talk::TalkState::Connecting) {
            self.stop_talk();
            return;
        }
        let me = Rc::downgrade(self);
        let t = talk::start(&self.stream_name(), move |s| {
            if let Some(me) = me.upgrade() {
                if let talk::TalkState::Error(e) = &s {
                    util::toast(&f("Talk: {a0}", &[("a0", e as &dyn std::fmt::Display)]));
                    me.talk.replace(None);
                    me.set_talk_state(talk::TalkState::Idle);
                    return;
                }
                if s == talk::TalkState::Idle {
                    me.talk.replace(None);
                }
                me.set_talk_state(s);
            }
        });
        self.talk.replace(Some(t));
    }

    fn set_talk_state(&self, s: talk::TalkState) {
        let talking = s == talk::TalkState::Talking;
        let connecting = s == talk::TalkState::Connecting;
        self.talking_chip.set_visible(talking);
        let content = adw::ButtonContent::builder().icon_name(if talking { "audio-input-microphone-symbolic" } else { "frigate-mic-none-symbolic" }).label(if talking { t("Stop talking") } else if connecting { t("Connecting…") } else { t("Talk") }).build();
        self.talk_button.set_child(Some(&content));
        if talking {
            self.talk_button.add_css_class("destructive-action");
            self.talk_button.remove_css_class("suggested-action");
        } else {
            self.talk_button.add_css_class("suggested-action");
            self.talk_button.remove_css_class("destructive-action");
        }
        self.imm_talk.set_icon_name(if talking { "audio-input-microphone-symbolic" } else { "frigate-mic-none-symbolic" });
        self.talk_state.replace(s);
    }
}

fn add_live_chip(ov: &gtk::Overlay) {
    let c = util::overlay_chip(t("LIVE"), Some("live-dot"), true);
    c.set_margin_start(12);
    c.set_margin_top(12);
    c.set_can_target(false);
    ov.add_overlay(&c);
}

pub fn page(win: &Window, camera: &str) -> adw::NavigationPage {
    let p = prefs::load();
    prefs::update(|p| p.last_camera = camera.to_string());
    let live = Live::new(camera, camera, p.start_muted, true);
    let zoom = Zoom::new(live.widget());
    // ---- header ----
    let bar = util::BackBar::new(&session::pretty(camera));
    let header = bar.hb.clone();
    let sub_row = util::hbox(6);
    sub_row.append(&util::dot("accent-dot"));
    let subtitle = util::label(&t("Live").to_uppercase(), &["ctrl-label", "accent"]);
    subtitle.set_wrap(false);
    sub_row.append(&subtitle);
    bar.subtitle_widget(&sub_row);
    let tune = util::square("frigate-tune-symbolic", t("Camera settings"));
    header.pack_end(&tune);
    let stream_button = gtk::MenuButton::builder().icon_name("frigate-hq-symbolic").tooltip_text(t("Stream")).visible(false).build();
    stream_button.add_css_class("ctrl-square");
    header.pack_end(&stream_button);
    // ---- video ----
    let frame = util::video_frame(zoom.widget());
    let vov = gtk::Overlay::new();
    vov.set_child(Some(&frame));
    let video_holder = util::vbox(0);
    video_holder.set_margin_start(16);
    video_holder.set_margin_end(16);
    video_holder.append(&vov);
    let full_holder = gtk::Overlay::new();
    full_holder.add_css_class("video-full");
    full_holder.set_vexpand(true);
    let full_wrap = gtk::Overlay::new();
    full_wrap.set_child(Some(&full_holder));
    full_wrap.set_vexpand(true);
    full_wrap.set_visible(false);
    add_live_chip(&vov);
    add_live_chip(&full_wrap);
    let zoom_chip = gtk::Button::with_label("");
    zoom_chip.add_css_class("video-chip");
    zoom_chip.set_halign(gtk::Align::End);
    zoom_chip.set_valign(gtk::Align::Start);
    zoom_chip.set_margin_top(12);
    zoom_chip.set_margin_end(12);
    zoom_chip.set_visible(false);
    vov.add_overlay(&zoom_chip);
    let talking_chip = util::overlay_chip(t("TALKING"), Some("alert-dot"), true);
    talking_chip.set_halign(gtk::Align::Center);
    talking_chip.set_margin_top(12);
    talking_chip.set_visible(false);
    vov.add_overlay(&talking_chip);
    let vbtns = util::hbox(2);
    vbtns.set_halign(gtk::Align::End);
    vbtns.set_valign(gtk::Align::End);
    vbtns.set_margin_end(6);
    vbtns.set_margin_bottom(6);
    let mute_button = util::video_button("audio-volume-muted-symbolic", t("Unmute"));
    vbtns.append(&mute_button);
    let fs_button = util::video_button("view-fullscreen-symbolic", t("Fullscreen"));
    vbtns.append(&fs_button);
    vov.add_overlay(&vbtns);
    let imm_buttons = util::hbox(4);
    imm_buttons.set_halign(gtk::Align::End);
    imm_buttons.set_valign(gtk::Align::End);
    imm_buttons.set_margin_end(8);
    imm_buttons.set_margin_bottom(8);
    let imm_talk = util::video_button("frigate-mic-none-symbolic", t("Talk"));
    imm_talk.set_visible(false);
    imm_buttons.append(&imm_talk);
    let imm_mute = util::video_button("audio-volume-muted-symbolic", t("Audio"));
    imm_buttons.append(&imm_mute);
    let imm_hist = util::video_button("document-open-recent-symbolic", t("History"));
    imm_buttons.append(&imm_hist);
    let imm_exit = util::video_button("view-restore-symbolic", t("Exit fullscreen"));
    imm_buttons.append(&imm_exit);
    full_wrap.add_overlay(&imm_buttons);
    // ---- dock: presets, PTZ, History and Talk ----
    let dock = util::vbox(0);
    dock.add_css_class("dock");
    dock.set_margin_start(16);
    dock.set_margin_end(16);
    dock.set_margin_bottom(16);
    dock.set_valign(gtk::Align::End);
    dock.set_vexpand(true);
    let dock_body = util::vbox(0);
    dock.append(&dock_body);
    let bottom = util::hbox(8);
    bottom.set_margin_start(16);
    bottom.set_margin_end(16);
    bottom.set_margin_top(12);
    bottom.set_margin_bottom(14);
    let history = gtk::Button::new();
    history.add_css_class("raised-button");
    let hb = util::hbox(8);
    hb.append(&gtk::Image::from_icon_name("document-open-recent-symbolic"));
    hb.append(&gtk::Label::new(Some(t("History"))));
    let history_badge = gtk::Label::new(None);
    history_badge.add_css_class("count-badge");
    history_badge.set_valign(gtk::Align::Center);
    history_badge.set_visible(false);
    hb.append(&history_badge);
    history.set_child(Some(&hb));
    bottom.append(&history);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bottom.append(&spacer);
    let talk_button = gtk::Button::new();
    talk_button.add_css_class("suggested-action");
    talk_button.add_css_class("talk-button");
    talk_button.set_visible(false);
    bottom.append(&talk_button);
    dock.append(&bottom);
    let content = util::vbox(12);
    content.append(&video_holder);
    content.append(&full_wrap);
    content.append(&dock);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    let bin = adw::BreakpointBin::new();
    bin.set_size_request(360, 140);
    bin.set_child(Some(&toolbar));
    let page = adw::NavigationPage::builder().title(session::pretty(camera)).child(&bin).build();
    let s = Rc::new(Screen {
        win: win.clone(),
        camera: camera.to_string(),
        info: RefCell::new(None),
        live: live.clone(),
        zoom: zoom.clone(),
        muted: Cell::new(p.start_muted),
        picked: Cell::new(None),
        socket: RefCell::new(None),
        toggles: RefCell::new(HashMap::new()),
        toggle_listeners: RefCell::new(vec![]),
        talk: RefCell::new(None),
        talk_state: RefCell::new(talk::TalkState::Idle),
        fullscreen: Cell::new(false),
        toolbar,
        subtitle,
        stream_button: stream_button.clone(),
        mute_buttons: [mute_button.clone(), imm_mute.clone()],
        fs_button: fs_button.clone(),
        zoom_chip: zoom_chip.clone(),
        talking_chip,
        imm_buttons,
        imm_talk: imm_talk.clone(),
        dock,
        dock_body,
        history_badge,
        talk_button: talk_button.clone(),
        frame,
        video_holder,
        full_holder,
        full_wrap,
    });
    s.update_mute();
    s.set_talk_state(talk::TalkState::Idle);
    win.keep_awake_while_shown(&content);
    // Landscape: the video fills the screen.
    let land = adw::Breakpoint::new(adw::BreakpointCondition::new_ratio(adw::BreakpointConditionRatioType::MinAspectRatio, 4, 3));
    // Weak: the breakpoint isn't a widget, so closing the screen doesn't drop these handlers.
    let s2 = Rc::downgrade(&s);
    land.connect_apply(move |_| {
        if let Some(s2) = s2.upgrade() {
            s2.set_immersive(true);
        }
    });
    let s2 = Rc::downgrade(&s);
    land.connect_unapply(move |_| {
        if let Some(s2) = s2.upgrade() {
            if !s2.fullscreen.get() {
                s2.set_immersive(false);
            }
        }
    });
    bin.add_breakpoint(land);
    // ---- wiring ----
    for b in [&mute_button, &imm_mute] {
        let s2 = s.clone();
        b.connect_clicked(move |_| {
            let m = !s2.muted.get();
            s2.muted.set(m);
            s2.live.set_muted(m);
            s2.update_mute();
        });
    }
    let s2 = s.clone();
    fs_button.connect_clicked(move |_| {
        s2.fullscreen.set(true);
        s2.win.widget().fullscreen();
        s2.set_immersive(true);
    });
    let s2 = s.clone();
    imm_exit.connect_clicked(move |_| {
        if s2.fullscreen.get() {
            s2.fullscreen.set(false);
            s2.win.widget().unfullscreen();
            s2.set_immersive(false);
        } else {
            s2.win.pop();
        }
    });
    // Weak: the zoom keeps its listeners, and the screen keeps the zoom.
    let s2 = Rc::downgrade(&s);
    zoom.on_change(move |z| {
        let Some(s2) = s2.upgrade() else { return };
        s2.zoom_chip.set_visible(z > 1.01);
        s2.zoom_chip.set_label(&f("{a0}× · reset", &[("a0", &util::fmt1(z as f64) as &dyn std::fmt::Display)]));
    });
    let z2 = zoom.clone();
    zoom_chip.connect_clicked(move |_| z2.reset());
    for b in [&history, &imm_hist] {
        let s2 = s.clone();
        b.connect_clicked(move |_| {
            if s2.fullscreen.get() {
                s2.fullscreen.set(false);
                s2.win.widget().unfullscreen();
                s2.set_immersive(false);
            }
            s2.win.push(&crate::ui::history::page(&s2.win, &s2.camera, None));
        });
    }
    for b in [&talk_button, &imm_talk] {
        let s2 = s.clone();
        b.connect_clicked(move |_| s2.toggle_talk());
    }
    let s2 = s.clone();
    tune.connect_clicked(move |_| toggles_sheet(&s2));
    // Leaving the screen ends talk and fullscreen; the socket only runs while it's shown.
    let s2 = s.clone();
    page.connect_hidden(move |_| {
        s2.stop_talk();
        s2.socket.replace(None);
        if s2.fullscreen.get() {
            s2.fullscreen.set(false);
            s2.win.widget().unfullscreen();
            s2.set_immersive(false);
        }
    });
    let s2 = s.clone();
    page.connect_showing(move |_| {
        if s2.socket.borrow().is_none() {
            connect_socket(&s2);
        }
    });
    // Out of sight (the lock, another app on top, the screen off): the same; the socket comes back with the page.
    let (s2, s3) = (Rc::downgrade(&s), Rc::downgrade(&s));
    crate::ui::covered::watch(
        &page,
        move || {
            if let Some(s) = s2.upgrade() {
                s.stop_talk();
                s.socket.replace(None);
            }
        },
        move || {
            if let Some(s) = s3.upgrade().filter(|s| s.socket.borrow().is_none()) {
                connect_socket(&s);
            }
        },
    );
    // ---- the camera's details, then the right stream ----
    let s2 = s.clone();
    rt::spawn_local(async move {
        let c = s2.camera.clone();
        let (info, ptz) = rt::run(async move {
            let info = frigate::cameras().await.ok().and_then(|l| l.into_iter().find(|x| x.name == c));
            let ptz = if info.as_ref().map(|i| i.has_onvif).unwrap_or(false) { frigate::ptz_info(&c).await } else { None };
            (info, ptz)
        })
        .await;
        s2.info.replace(info);
        s2.update_subtitle();
        s2.live.set_stream(&s2.stream_name());
        build_stream_menu(&s2);
        build_ptz(&s2, ptz);
        check_talk(&s2);
    });
    // For checking screens on a device: FRIGATECTRL_SHEET=toggles|talk.
    match crate::test_env("FRIGATECTRL_SHEET").as_deref() {
        Ok("toggles") => {
            let s2 = s.clone();
            glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || toggles_sheet(&s2));
        }
        Ok("talk") => {
            let s2 = s.clone();
            glib::timeout_add_local_once(std::time::Duration::from_secs(4), move || s2.toggle_talk());
        }
        _ => {}
    }
    // New alerts of the last 24 hours on the History button.
    let s2 = s.clone();
    rt::spawn_local(async move {
        let c = s2.camera.clone();
        let n = rt::run(async move {
            let now = util::now_f();
            frigate::reviews(&c, now - 86400.0, now).await.map(|l| l.iter().filter(|r| r.is_alert() && !r.reviewed).count()).ok()
        })
        .await;
        if let Some(n) = n.filter(|n| *n > 0) {
            s2.history_badge.set_text(&n.min(99).to_string());
            s2.history_badge.set_visible(true);
        }
    });
    page
}

fn check_talk(s: &Rc<Screen>) {
    let s2 = s.clone();
    let stream = s.stream_name();
    rt::spawn_local(async move {
        let ok = rt::run(async move { frigate::supports_talk(&stream).await }).await;
        s2.talk_button.set_visible(ok);
        s2.imm_talk.set_visible(ok);
    });
}

fn build_stream_menu(s: &Rc<Screen>) {
    let streams = s.streams();
    if streams.len() < 2 {
        return;
    }
    let pop = gtk::Popover::new();
    let col = util::vbox(2);
    for (i, st) in streams.iter().enumerate() {
        let b = gtk::Button::with_label(&st.label);
        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
            util::menu_text(&l);
        }
        b.add_css_class("flat");
        if i == s.stream_index() {
            b.add_css_class("heading");
        }
        let (s2, p2) = (s.clone(), pop.clone());
        b.connect_clicked(move |_| {
            p2.popdown();
            s2.picked.set(Some(i));
            s2.update_subtitle();
            s2.live.set_stream(&s2.stream_name());
            s2.stop_talk();
            check_talk(&s2);
            build_stream_menu(&s2);
        });
        col.append(&b);
    }
    pop.set_child(Some(&col));
    s.stream_button.set_popover(Some(&pop));
}

fn connect_socket(s: &Rc<Screen>) {
    let w = Rc::downgrade(s);
    let cam = s.camera.clone();
    let sock = socket::Socket::connect(
        move |topic, payload| {
            let Some(s) = w.upgrade() else { return };
            if topic == "camera_activity" {
                if let Ok(v) = serde_json::from_str::<Value>(payload) {
                    let cfg = v.o(&cam).o("config");
                    for (feature, key, ..) in TOGGLES {
                        if let Some(b) = cfg.get(key).and_then(|x| x.as_bool()) {
                            s.toggles.borrow_mut().insert(feature.to_string(), b);
                        }
                    }
                }
            } else if let Some(feature) = topic.strip_prefix(&format!("{cam}/")).and_then(|r| r.strip_suffix("/state")) {
                if TOGGLES.iter().any(|x| x.0 == feature) {
                    s.toggles.borrow_mut().insert(feature.to_string(), payload.eq_ignore_ascii_case("ON"));
                }
            } else {
                return;
            }
            let held = s.toggle_listeners.borrow().clone();
            for l in held.iter() {
                l();
            }
        },
        || {},
    );
    sock.request_state();
    s.socket.replace(Some(sock));
}

fn send_ptz(s: &Screen, cmd: &str) {
    if let Some(sock) = s.socket.borrow().as_ref() {
        sock.ptz(&s.camera, cmd);
    }
}

fn toggles_sheet(s: &Rc<Screen>) {
    let d = adw::Dialog::new();
    let name = s.info.borrow().as_ref().map(|i| i.display_name()).unwrap_or_else(|| t("Camera").to_string());
    d.set_title(&f("{a0} settings", &[("a0", &name as &dyn std::fmt::Display)]));
    let col = util::vbox(10);
    util::margins(&col, 4, 20, 24);
    col.append(&util::label(t("Changes apply straight away. Older Frigate versions reset them when Frigate restarts."), &["caption", "dim-label"]));
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let info = s.info.borrow().clone();
    let mut redraws: Vec<Box<dyn Fn()>> = vec![];
    for (feature, _, title, desc, icon) in TOGGLES {
        let show = match feature {
            "audio" => info.as_ref().map(|i| i.has_audio_detection).unwrap_or(false),
            "notifications" => info.as_ref().map(|i| i.has_notifications).unwrap_or(false),
            _ => true,
        };
        if !show {
            continue;
        }
        let row = adw::ActionRow::builder().title(t(title)).subtitle(t(desc)).build();
        let im = gtk::Image::from_icon_name(icon);
        row.add_prefix(&im);
        let sw = gtk::Switch::new();
        sw.set_valign(gtk::Align::Center);
        let sp = adw::Spinner::new();
        row.add_suffix(&sp);
        row.add_suffix(&sw);
        row.set_activatable_widget(Some(&sw));
        let guard = Rc::new(Cell::new(false));
        let (s2, g2) = (s.clone(), guard.clone());
        sw.connect_active_notify(move |sw| {
            if g2.get() {
                return;
            }
            let on = sw.is_active();
            s2.toggles.borrow_mut().insert(feature.to_string(), on);
            if let Some(sock) = s2.socket.borrow().as_ref() {
                sock.publish(&format!("{}/{feature}/set", s2.camera), if on { "ON" } else { "OFF" });
            }
        });
        let (s3, sw2, sp2, im2) = (Rc::downgrade(s), sw.clone(), sp.clone(), im.clone());
        let redraw = move || {
            let Some(s) = s3.upgrade() else { return };
            let v = s.toggles.borrow().get(feature).copied();
            sp2.set_visible(v.is_none());
            sw2.set_visible(v.is_some());
            if let Some(v) = v {
                guard.set(true);
                sw2.set_active(v);
                guard.set(false);
                if v { im2.add_css_class("accent") } else { im2.remove_css_class("accent") }
            }
        };
        redraw();
        redraws.push(Box::new(redraw));
        list.append(&row);
    }
    col.append(&list);
    let redraws = Rc::new(redraws);
    let r2 = redraws.clone();
    s.toggle_listeners.borrow_mut().push(std::rc::Rc::new(move || r2.iter().for_each(|f| f())));
    let s2 = s.clone();
    d.connect_closed(move |_| s2.toggle_listeners.borrow_mut().clear());
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&util::sheet_bar(&d, ""));
    tv.set_content(Some(&col));
    d.set_child(Some(&tv));
    util::present_low(&d);
}

fn build_ptz(s: &Rc<Screen>, ptz: Option<frigate::Ptz>) {
    let Some(p) = ptz else { return };
    let body = &s.dock_body;
    if !p.presets.is_empty() {
        let l = util::section_label(t("Presets"));
        l.set_margin_start(20);
        l.set_margin_top(14);
        l.set_margin_bottom(8);
        body.append(&l);
        let chips: Vec<gtk::Widget> = p
            .presets
            .iter()
            .map(|name| {
                let b = util::icon_text_button("user-bookmarks-symbolic", &name.replace('_', " "), &["ctrl-chip"]);
                let (s2, n) = (s.clone(), name.clone());
                b.connect_clicked(move |_| send_ptz(&s2, &format!("preset_{n}")));
                b.upcast()
            })
            .collect();
        body.append(&util::chip_row(&chips));
    }
    if p.pan_tilt() || p.zoom() || p.focus() {
        let row = gtk::CenterBox::new();
        row.set_margin_top(14);
        row.set_margin_start(20);
        row.set_margin_end(20);
        row.set_height_request(172);
        if p.pan_tilt() {
            row.set_center_widget(Some(&joystick(s)));
        }
        if p.zoom() || p.focus() {
            let pills = util::vbox(10);
            pills.set_valign(gtk::Align::Center);
            if p.zoom() {
                pills.append(&pill(s, &[("list-add-symbolic", "Zoom in", "ZOOM_IN"), ("list-remove-symbolic", "Zoom out", "ZOOM_OUT")]));
            }
            if p.focus() {
                pills.append(&pill(s, &[("frigate-center-focus-symbolic", "Focus near", "FOCUS_IN"), ("frigate-center-focus-weak-symbolic", "Focus far", "FOCUS_OUT")]));
            }
            if p.pan_tilt() { row.set_end_widget(Some(&pills)) } else { row.set_center_widget(Some(&pills)) }
        }
        body.append(&row);
    }
}

/// Hold-to-move buttons (zoom or focus): the command while pressed, STOP when let go.
fn pill(s: &Rc<Screen>, buttons: &[(&str, &'static str, &'static str)]) -> gtk::Box {
    let b = util::vbox(4);
    b.add_css_class("ptz-pill");
    for (icon, label, cmd) in buttons {
        let btn = gtk::Button::from_icon_name(icon);
        btn.set_tooltip_text(Some(t(label)));
        btn.add_css_class("ptz-hold");
        let g = gtk::GestureClick::new();
        let (s2, c) = (s.clone(), cmd.to_string());
        let bw = btn.downgrade();
        g.connect_pressed(move |_, _, _, _| {
            if let Some(b) = bw.upgrade() {
                b.add_css_class("pressed");
            }
            util::haptic_tick();
            send_ptz(&s2, &c);
        });
        let s3 = s.clone();
        let bw = btn.downgrade();
        let stop = Rc::new(move || {
            if let Some(b) = bw.upgrade() {
                b.remove_css_class("pressed");
            }
            send_ptz(&s3, "STOP");
        });
        let st2 = stop.clone();
        g.connect_released(move |_, _, _, _| st2());
        g.connect_cancel(move |_, _| stop());
        btn.add_controller(g);
        b.append(&btn);
    }
    b
}

/// The pan/tilt joystick: drag towards a direction to move, let go to stop.
fn joystick(s: &Rc<Screen>) -> gtk::Widget {
    let size = 168.0;
    let knob = 56.0;
    let travel = (size - knob) / 2.0;
    let area = gtk::DrawingArea::new();
    area.set_content_width(size as i32);
    area.set_content_height(size as i32);
    area.add_css_class("joystick");
    let thumb = Rc::new(Cell::new((0.0f64, 0.0f64)));
    let dir: Rc<RefCell<Option<&'static str>>> = Rc::new(RefCell::new(None));
    let (th, d2) = (thumb.clone(), dir.clone());
    area.set_draw_func(move |a, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let fg = a.color();
        let accent = crate::theme::accent_rgba();
        let (cx, cy) = (w / 2.0, h / 2.0);
        let active = *d2.borrow();
        for (name, ax, ay, rot) in [("MOVE_UP", cx, 16.0, 0.0), ("MOVE_DOWN", cx, h - 16.0, std::f64::consts::PI), ("MOVE_LEFT", 16.0, cy, -std::f64::consts::FRAC_PI_2), ("MOVE_RIGHT", w - 16.0, cy, std::f64::consts::FRAC_PI_2)] {
            let c = if active == Some(name) { accent } else { gtk::gdk::RGBA::new(fg.red(), fg.green(), fg.blue(), 0.45) };
            cr.save().ok();
            cr.translate(ax, ay);
            cr.rotate(rot);
            cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
            cr.set_line_width(2.5);
            cr.move_to(-6.0, 3.0);
            cr.line_to(0.0, -3.0);
            cr.line_to(6.0, 3.0);
            let _ = cr.stroke();
            cr.restore().ok();
        }
        let (tx, ty) = th.get();
        let (kx, ky) = (cx + tx - knob / 2.0, cy + ty - knob / 2.0);
        let r = 18.0;
        cr.new_sub_path();
        cr.arc(kx + knob - r, ky + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.arc(kx + knob - r, ky + knob - r, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.arc(kx + r, ky + knob - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
        cr.arc(kx + r, ky + r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
        cr.close_path();
        if active.is_some() {
            cr.set_source_rgba(accent.red() as f64, accent.green() as f64, accent.blue() as f64, 1.0);
        } else {
            cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.16);
        }
        let _ = cr.fill();
    });
    let drag = gtk::GestureDrag::new();
    let start = Rc::new(Cell::new((0.0, 0.0)));
    let update = {
        let (s2, th, d2, a) = (s.clone(), thumb.clone(), dir.clone(), area.downgrade());
        Rc::new(move |x: f64, y: f64| {
            let (ox, oy) = (x - size / 2.0, y - size / 2.0);
            let d = (ox * ox + oy * oy).sqrt();
            let (ox, oy) = if d > travel { (ox * travel / d, oy * travel / d) } else { (ox, oy) };
            th.set((ox, oy));
            let nd = if d < travel * 0.28 {
                None
            } else if ox.abs() > oy.abs() {
                Some(if ox > 0.0 { "MOVE_RIGHT" } else { "MOVE_LEFT" })
            } else {
                Some(if oy > 0.0 { "MOVE_DOWN" } else { "MOVE_UP" })
            };
            if nd != *d2.borrow() {
                if d2.borrow().is_some() {
                    send_ptz(&s2, "STOP");
                }
                if let Some(n) = nd {
                    send_ptz(&s2, n);
                    util::haptic_tick();
                }
                d2.replace(nd);
            }
            if let Some(a) = a.upgrade() {
                a.queue_draw();
            }
        })
    };
    let (u1, st1) = (update.clone(), start.clone());
    drag.connect_drag_begin(move |g, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        st1.set((x, y));
        u1(x, y);
    });
    let (u2, st2) = (update.clone(), start.clone());
    drag.connect_drag_update(move |_, dx, dy| {
        let (x, y) = st2.get();
        u2(x + dx, y + dy);
    });
    let end = {
        let (s2, th, d2, a) = (s.clone(), thumb.clone(), dir.clone(), area.downgrade());
        Rc::new(move || {
            if d2.borrow().is_some() {
                send_ptz(&s2, "STOP");
            }
            d2.replace(None);
            // Springs back to the middle.
            let (th, a) = (th.clone(), a.clone());
            glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
                let (x, y) = th.get();
                let (nx, ny) = (x * 0.7, y * 0.7);
                th.set(if nx.abs() < 0.5 && ny.abs() < 0.5 { (0.0, 0.0) } else { (nx, ny) });
                if let Some(a) = a.upgrade() {
                    a.queue_draw();
                }
                if th.get() == (0.0, 0.0) { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
            });
        })
    };
    let e2 = end.clone();
    drag.connect_drag_end(move |_, _, _| e2());
    drag.connect_cancel(move |_, _| end());
    area.add_controller(drag);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.upcast()
}
