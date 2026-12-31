// SPDX-License-Identifier: GPL-3.0-only
//! The Cameras tab (CamerasScreen.kt): unreviewed alerts of the last 24 hours in the hero card,
//! camera groups, the live wall, Birdseye and Frigate 0.18's profiles, and a grid of cameras with
//! live snapshots and a badge for their new alerts.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::{api, frigate};
use crate::data::{prefs, session, socket};
use crate::i18n::{f, pf, t};
use crate::rt;
use crate::ui::home::tab_title;
use crate::ui::window::Window;
use crate::ui::{img, setup, util};

struct State {
    cameras: Vec<frigate::Camera>,
    groups: Vec<frigate::Group>,
    alerts: HashMap<String, i64>,
    profiles: Option<frigate::Profiles>,
    error: Option<String>,
    loaded: bool,
}

pub fn view(win: &Window) -> gtk::Widget {
    let col = util::vbox(10);
    util::margins(&col, 0, 16, 104);
    let body = util::vbox(10);
    let scroll = util::scroll(&util::clamp(&col));
    let group = Rc::new(RefCell::new(None::<String>));
    let state = Rc::new(RefCell::new(State { cameras: vec![], groups: vec![], alerts: HashMap::new(), profiles: None, error: None, loaded: false }));
    let (title, sub) = tab_title(t("NVR · CONNECTING"), t("Cameras"));
    col.append(&title);
    col.append(&body);
    let redraw: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let draw: Rc<dyn Fn()> = {
        let (body, state, group, win, title, sub, redraw) = (body.clone(), state.clone(), group.clone(), win.clone(), title.clone(), sub.clone(), redraw.clone());
        Rc::new(move || {
            crate::ui::util::let_go(&body);
            while let Some(c) = body.first_child() {
                body.remove(&c);
            }
            while let Some(c) = sub.first_child() {
                sub.remove(&c);
            }
            let st = state.borrow();
            let p = prefs::load();
            let g = group.borrow().clone();
            let in_group = g.as_ref().and_then(|g| st.groups.iter().find(|x| &x.name == g)).map(|x| x.cameras.clone());
            let visible: Vec<frigate::Camera> = st.cameras.iter().filter(|c| p.show_disabled || c.enabled).filter(|c| in_group.as_ref().map(|l| l.contains(&c.name)).unwrap_or(true)).cloned().collect();
            let total: i64 = st.alerts.values().sum();
            // The label above the title.
            if let Some(l) = title.first_child().and_downcast::<gtk::Label>() {
                l.set_text(&if st.loaded { t("NVR · ONLINE") } else { t("NVR · CONNECTING") }.to_uppercase());
            }
            let s = session::server();
            let mut parts = vec![s.host()];
            if st.loaded {
                parts.push(pf(visible.len() as i64, "{a0} cam", "{a0} cams", &[("a0", &visible.len() as &dyn std::fmt::Display)]));
            }
            if total > 0 {
                parts.push(pf(total, "{a0} new alert", "{a0} new alerts", &[("a0", &total as &dyn std::fmt::Display)]));
            }
            sub.append(&util::label(&parts.join(t(" · ")), &["mono", "dim-label"]));
            if s.is_http() {
                sub.append(&setup::not_encrypted_badge());
            }
            if !st.loaded {
                if let Some(e) = &st.error {
                    let b = util::vbox(12);
                    b.set_margin_top(56);
                    let i = gtk::Image::from_icon_name("network-offline-symbolic");
                    i.set_pixel_size(40);
                    i.add_css_class("dim-label");
                    b.append(&i);
                    let tl = util::label(t("Can't reach Frigate"), &["title-3"]);
                    tl.set_xalign(0.5);
                    b.append(&tl);
                    let el = util::label(e, &["dim-label"]);
                    el.set_xalign(0.5);
                    el.set_justify(gtk::Justification::Center);
                    b.append(&el);
                    let r = util::retry();
                    let rd = redraw.clone();
                    r.connect_clicked(move |_| {
                        if let Some(f) = { let c = rd.borrow().clone(); c } {
                            f();
                        }
                    });
                    b.append(&r);
                    // The login is gone (or can't be opened any more): trying again doesn't bring it back.
                    if crate::api::login_wanted(e) {
                        r.remove_css_class("suggested-action");
                        let l = util::button(t("Log in"), &["suggested-action", "big-button"]);
                        let w = win.clone();
                        l.connect_clicked(move |_| w.show_setup(true));
                        b.insert_child_after(&l, Some(&el));
                    }
                    body.append(&b);
                } else {
                    body.append(&util::spinner());
                }
                return;
            }
            // The hero: unreviewed alerts of the last 24 hours.
            let hb = util::hbox(10);
            let n = gtk::Label::new(Some(&format!("{:02}", total.min(99))));
            n.add_css_class("hero-number");
            hb.append(&n);
            let unit = util::line(&pf(total, "new alert", "new alerts", &[]), &["hero-unit"]);
            unit.set_valign(gtk::Align::End);
            unit.set_margin_bottom(8);
            hb.append(&unit);
            body.append(&util::hero(t("Alerts · last 24 h"), &pf(visible.len() as i64, "{a0} cam", "{a0} cams", &[("a0", &visible.len() as &dyn std::fmt::Display)]), &hb));
            // Camera groups.
            if !st.groups.is_empty() {
                let mut chips = vec![];
                let all = util::chip(t("All"), g.is_none());
                let (gr, d) = (group.clone(), redraw.clone());
                all.connect_clicked(move |_| {
                    gr.replace(None);
                    redraw_now(&d);
                });
                chips.push(all.upcast::<gtk::Widget>());
                for grp in &st.groups {
                    let c = util::chip(&session::pretty(&grp.name), g.as_deref() == Some(grp.name.as_str()));
                    let (gr, d, name) = (group.clone(), redraw.clone(), grp.name.clone());
                    c.connect_clicked(move |_| {
                        let now = gr.borrow().clone();
                        gr.replace(if now.as_deref() == Some(name.as_str()) { None } else { Some(name.clone()) });
                        redraw_now(&d);
                    });
                    chips.push(c.upcast());
                }
                body.append(&chip_row(&chips));
            }
            // The live wall, Birdseye and the profile.
            let wall_count = visible.iter().filter(|c| c.enabled).count();
            let birdseye = frigate::birdseye_live();
            let mut views: Vec<gtk::Widget> = vec![];
            if wall_count >= 2 {
                let b = chip_button("view-grid-symbolic", t("Live wall"), false);
                let (w, gr) = (win.clone(), group.clone());
                b.connect_clicked(move |_| w.open_route(&format!("wall:{}", gr.borrow().clone().unwrap_or_default())));
                views.push(b.upcast());
            }
            if birdseye {
                let b = chip_button("view-grid-symbolic", t("Birdseye"), false);
                let w = win.clone();
                b.connect_clicked(move |_| w.open_route("birdseye"));
                views.push(b.upcast());
            }
            if let Some(pr) = &st.profiles {
                let active = pr.list.iter().find(|x| Some(&x.name) == pr.active.as_ref()).map(|x| x.friendly.clone()).unwrap_or_else(|| t("None").to_string());
                let b = chip_button("frigate-tune-symbolic", &f("Profile: {a0}", &[("a0", &active as &dyn std::fmt::Display)]), pr.active.is_some());
                let (pr2, st2, d) = (pr.clone(), state.clone(), redraw.clone());
                b.connect_clicked(move |_| {
                    let (st3, d2) = (st2.clone(), d.clone());
                    profile_picker(&pr2, move |now| {
                        if let Some(p) = st3.borrow_mut().profiles.as_mut() {
                            p.active = now;
                        }
                        redraw_now(&d2);
                    });
                });
                views.push(b.upcast());
            }
            if !views.is_empty() {
                body.append(&chip_row(&views));
            }
            if visible.is_empty() {
                let e = util::vbox(6);
                e.set_margin_top(48);
                let tl = util::label(t("No cameras here"), &["title-3"]);
                tl.set_xalign(0.5);
                e.append(&tl);
                let bl = util::label(t("Nothing matches this view."), &["dim-label"]);
                bl.set_xalign(0.5);
                e.append(&bl);
                body.append(&e);
                return;
            }
            let grid = gtk::FlowBox::new();
            grid.set_selection_mode(gtk::SelectionMode::None);
            grid.set_homogeneous(true);
            grid.set_column_spacing(10);
            grid.set_row_spacing(10);
            let cols = p.grid_columns.min(3);
            if cols == 0 {
                grid.set_min_children_per_line(1);
                grid.set_max_children_per_line(6);
            } else {
                grid.set_min_children_per_line(cols);
                grid.set_max_children_per_line(cols);
            }
            for c in &visible {
                let card = camera_card(&win, c, st.alerts.get(&c.name).copied().unwrap_or(0), cols >= 2, p.thumb_refresh);
                grid.append(&card);
            }
            body.append(&grid);
        })
    };
    let load: Rc<dyn Fn()> = {
        let (state, draw) = (state.clone(), draw.clone());
        Rc::new(move || {
            let (state, draw) = (state.clone(), draw.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let now = util_now();
                    // The unread-alert counts are asked for while the cameras load, not after them.
                    let unread = tokio::spawn(async move { frigate::reviews("all", now - 86400.0, now).await });
                    let cams = frigate::cameras().await;
                    let profiles = if frigate::is_018().await { frigate::profiles().await.ok().filter(|p| !p.list.is_empty()) } else { None };
                    let unread = unread.await.ok().and_then(|r| r.ok());
                    (cams, profiles, unread)
                })
                .await;
                {
                    let mut st = state.borrow_mut();
                    match r.0 {
                        Ok(c) => {
                            st.cameras = c;
                            st.groups = frigate::groups();
                            st.loaded = true;
                            st.error = None;
                        }
                        Err(e) => st.error = Some(util::err_text(&e)),
                    }
                    if r.1.is_some() {
                        st.profiles = r.1;
                    }
                    if let Some(list) = r.2 {
                        let mut m = HashMap::new();
                        for x in list.iter().filter(|x| x.is_alert() && !x.reviewed) {
                            *m.entry(x.camera.clone()).or_insert(0) += 1;
                        }
                        st.alerts = m;
                    }
                }
                draw();
            });
        })
    };
    redraw.replace(Some(load.clone()));
    // Chip taps only draw again; Retry loads again.
    let redraw_draw: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(Some(draw.clone())));
    let _ = redraw_draw;
    DRAW.with(|d| d.replace(Some(draw.clone())));
    draw();
    load();
    let l2 = load.clone();
    crate::ui::pull::on_pull(&scroll, move || l2());
    // After each alert check, and when coming back to the tab.
    let l3 = load.clone();
    win.add_refresher(&scroll, Rc::new(move || l3()));
    let last = Rc::new(Cell::new(glib::monotonic_time()));
    let l4 = load.clone();
    scroll.connect_map(move |_| {
        let n = glib::monotonic_time();
        if n - last.get() > 20_000_000 {
            last.set(n);
            l4();
        }
    });
    scroll.upcast()
}

thread_local! {
    static DRAW: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Chips only change what's shown: drawn again without loading.
fn redraw_now(_load: &Rc<RefCell<Option<Rc<dyn Fn()>>>>) {
    if let Some(d) = DRAW.with(|d| d.borrow().clone()) {
        d();
    }
}

fn util_now() -> f64 {
    util::now_f()
}

fn chip_row(chips: &[gtk::Widget]) -> gtk::ScrolledWindow {
    let s = util::chip_row(chips);
    if let Some(b) = s.child().and_then(|v| v.first_child()) {
        b.set_margin_start(0);
        b.set_margin_end(0);
    }
    s
}

fn chip_button(icon: &str, text: &str, active: bool) -> gtk::Button {
    // (On one line: the row it stands in scrolls sideways and is one line high, so a second line was cut off.)
    let b = gtk::Button::builder().child(&adw::ButtonContent::builder().icon_name(icon).label(text).build()).css_classes(["ctrl-chip"]).build();
    if active {
        b.add_css_class("checked");
    }
    b
}

fn camera_card(win: &Window, cam: &frigate::Camera, alerts: i64, compact: bool, refresh: u32) -> gtk::Widget {
    let ov = gtk::Overlay::new();
    let frame = crate::ui::ratio::RatioBox::new(16.0 / 9.0, &ov);
    frame.add_css_class("camera-card");
    frame.set_size_request(if compact { 100 } else { 280 }, -1);
    if cam.enabled {
        let pic = img::picture(true);
        ov.set_child(Some(&pic));
        let sp = adw::Spinner::new();
        sp.set_size_request(22, 22);
        sp.set_halign(gtk::Align::Center);
        sp.set_valign(gtk::Align::Center);
        ov.add_overlay(&sp);
        let sp2 = sp.clone();
        img::refreshing(&pic, frigate::latest_jpg(&cam.name, if compact { 240 } else { 360 }), refresh as u64 * 1000, Some(Rc::new(move |_| sp2.set_visible(false))));
    } else {
        let b = util::vbox(6);
        b.set_valign(gtk::Align::Center);
        b.set_halign(gtk::Align::Center);
        let i = gtk::Image::from_icon_name("frigate-videocam-off-symbolic");
        i.add_css_class("dim-label");
        b.append(&i);
        b.append(&util::section_label(t("Disabled")));
        ov.set_child(Some(&b));
    }
    // Badges at the top right.
    let badges = util::hbox(6);
    badges.set_halign(gtk::Align::End);
    badges.set_valign(gtk::Align::Start);
    badges.set_margin_top(10);
    badges.set_margin_end(10);
    if alerts > 0 {
        let b = util::hbox(4);
        b.add_css_class("alert-badge");
        let i = gtk::Image::from_icon_name("frigate-bell-symbolic");
        i.set_pixel_size(12);
        b.append(&i);
        b.append(&gtk::Label::new(Some(&alerts.to_string())));
        badges.append(&b);
    }
    if cam.has_onvif {
        let b = util::hbox(0);
        b.add_css_class("scrim-badge");
        let i = gtk::Image::from_icon_name("frigate-ptz-symbolic");
        i.set_pixel_size(12);
        i.set_tooltip_text(Some("PTZ"));
        b.append(&i);
        badges.append(&b);
    }
    ov.add_overlay(&badges);
    // The name on a dark scrim, with the live dot.
    let bar = util::hbox(8);
    bar.add_css_class("name-scrim");
    if compact {
        bar.add_css_class("compact");
    }
    bar.set_valign(gtk::Align::End);
    bar.append(&util::dot(if cam.enabled { "accent-dot" } else { "inactive-dot" }));
    let name = util::line(&cam.display_name().to_uppercase(), &["camera-name"]);
    name.set_hexpand(true);
    bar.append(&name);
    if cam.enabled {
        bar.append(&util::line(t("LIVE"), &["live-label"]));
    }
    ov.add_overlay(&bar);
    let (w, n) = (win.clone(), cam.name.clone());
    util::clickable(&frame, move || w.open_route(&format!("camera:{n}")));
    frame.upcast()
}

/// Frigate 0.18's profiles: pick one (or none) and confirm; Frigate then applies that profile's
/// settings. The switch goes over Frigate's websocket ("profile/set"), like in its own web page, and
/// is checked afterwards by asking which profile is active.
fn profile_picker(state: &frigate::Profiles, changed: impl Fn(Option<String>) + Clone + 'static) {
    let d = adw::Dialog::new();
    d.set_title(t("Frigate profile"));
    let col = util::vbox(10);
    util::margins(&col, 8, 20, 28);
    col.append(&util::label(t("A profile is a set of settings in your Frigate config (which cameras detect, record or notify, for example) that is switched on as a whole."), &["caption", "dim-label"]));
    let mut options: Vec<(Option<String>, String)> = vec![(None, t("None").to_string())];
    options.extend(state.list.iter().map(|p| (Some(p.name.clone()), p.friendly.clone())));
    let flow = gtk::FlowBox::new();
    flow.set_selection_mode(gtk::SelectionMode::None);
    flow.set_column_spacing(8);
    flow.set_row_spacing(8);
    for (name, label) in options {
        let c = util::chip(&label, state.active == name);
        // (A long name in large text made the panel wider than the screen.)
        crate::ui::fit::button(c.upcast_ref());
        let (d2, ch, active) = (d.clone(), changed.clone(), state.active.clone());
        c.connect_clicked(move |c| {
            c.set_active(active == name);
            if active == name {
                return;
            }
            let (d3, ch2, name2) = (d2.clone(), ch.clone(), name.clone());
            let body = if name.is_none() { t("Frigate goes back to the settings from its config, without a profile.") } else { t("Frigate applies this profile's settings to your cameras straight away.") };
            util::confirm(&f("Switch to {a0}?", &[("a0", &label as &dyn std::fmt::Display)]), Some(body), t("Switch"), false, move || {
                let (d4, ch3, name3) = (d3.clone(), ch2.clone(), name2.clone());
                switch_profile(name3, move |ok, now| {
                    if ok {
                        ch3(now);
                        d4.close();
                    } else {
                        util::toast(t("Frigate didn't switch the profile. Your account may not be allowed to."));
                    }
                });
            });
        });
        flow.append(&c);
    }
    col.append(&flow);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&util::sheet_bar(&d, ""));
    tv.set_content(Some(&col));
    d.set_child(Some(&tv));
    util::present_low(&d);
}

fn switch_profile(name: Option<String>, done: impl Fn(bool, Option<String>) + 'static) {
    let sock = socket::Socket::connect(|_, _| {}, || {});
    sock.publish("profile/set", name.as_deref().unwrap_or("none"));
    rt::spawn_local(async move {
        let want = name.clone();
        let now = rt::run(async move {
            let mut now = None;
            for _ in 0..6 {
                tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                if let Ok(a) = frigate::active_profile().await {
                    now = a;
                    if now == want {
                        break;
                    }
                }
            }
            now
        })
        .await;
        drop(sock);
        done(now == name, now);
    });
    let _ = api();
}
