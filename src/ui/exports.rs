// SPDX-License-Identifier: GPL-3.0-only
//! The Exports tab (ExportsScreen.kt, ExportProgressUi.kt): Frigate's server-side exports, newest
//! first, refreshing every few seconds while one is being made (with a percentage on Frigate 0.18
//! and newer); play, save, share, rename or delete them. Also the bar in History that follows an
//! export started there until it's ready.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::{frigate, proxy};
use crate::data::{clips, session};
use crate::i18n::{f, pf, t};
use crate::media::player::Player;
use crate::rt;
use crate::ui::home::tab_title;
use crate::ui::window::Window;
use crate::ui::{img, util};

/// "Waiting to start", "Being made · 42 %", "Ready" or "Export failed".
pub fn progress_label(p: &frigate::ExportProgress) -> String {
    match p {
        frigate::ExportProgress::Queued | frigate::ExportProgress::Unknown => t("Waiting to start").into(),
        frigate::ExportProgress::Running(Some(fr)) => f("Being made · {a0}\u{a0}%", &[("a0", &((fr * 100.0) as i64) as &dyn std::fmt::Display)]),
        frigate::ExportProgress::Running(None) => t("Being made").into(),
        frigate::ExportProgress::Ready => t("Ready").into(),
        frigate::ExportProgress::Failed(_) => t("Export failed").into(),
    }
}

struct Tab {
    win: Window,
    list: RefCell<Option<Vec<frigate::Export>>>,
    jobs: RefCell<HashMap<String, frigate::ExportJob>>,
    error: RefCell<Option<String>>,
    camera: RefCell<Option<String>>,
    busy: RefCell<Option<String>>,
    busy_progress: Cell<Option<f64>>,
    body: gtk::Box,
    title: gtk::Box,
    sub: gtk::Box,
    epoch: Cell<u64>,
}

pub fn view(win: &Window) -> gtk::Widget {
    let col = util::vbox(8);
    util::margins(&col, 0, 20, 104);
    let (title, sub) = tab_title(t("FRIGATE · EXPORTS"), t("Exports"));
    col.append(&title);
    let body = util::vbox(0);
    col.append(&body);
    let scroll = util::scroll(&util::clamp(&col));
    let tab = Rc::new(Tab { win: win.clone(), list: RefCell::new(None), jobs: RefCell::new(HashMap::new()), error: RefCell::new(None), camera: RefCell::new(None), busy: RefCell::new(None), busy_progress: Cell::new(None), body, title, sub, epoch: Cell::new(0) });
    draw(&tab);
    // Loads while shown: every 3 s while one is being made, else every 30 s.
    let t2 = tab.clone();
    // Polls only while on screen (not behind another app either).
    {
        let t3 = t2.clone();
        util::on_screen(&scroll, move |on| if on { poll(&t3) } else { t3.epoch.set(t3.epoch.get() + 1) });
    }
    let t2 = tab.clone();
    scroll.connect_unmap(move |_| t2.epoch.set(t2.epoch.get() + 1));
    let t2 = tab.clone();
    crate::ui::pull::on_pull(&scroll, move || poll(&t2));
    scroll.upcast()
}

fn poll(tab: &Rc<Tab>) {
    let g = tab.epoch.get() + 1;
    tab.epoch.set(g);
    let tab = tab.clone();
    rt::spawn_local(async move {
        loop {
            let r = rt::run(async {
                let list = frigate::exports().await?;
                let jobs = if list.iter().any(|e| e.in_progress) { frigate::export_jobs().await } else { vec![] };
                anyhow::Ok((list, jobs))
            })
            .await;
            util::at_rest(&tab.body).await;
            if tab.epoch.get() != g {
                return;
            }
            // Drawn again only for something new: at rest nothing moves.
            let said = |tab: &Tab| {
                let jobs: std::collections::BTreeMap<_, _> = tab.jobs.borrow().iter().map(|(k, v)| (k.clone(), format!("{v:?}"))).collect();
                format!("{:?} {jobs:?} {:?}", tab.list.borrow(), tab.error.borrow())
            };
            let before = said(&tab);
            match r {
                Ok((list, jobs)) => {
                    tab.jobs.replace(jobs.into_iter().map(|j| (j.id.clone(), j)).collect());
                    tab.list.replace(Some(list));
                    tab.error.replace(None);
                }
                Err(e) => {
                    tab.error.replace(Some(util::err_text(&e)));
                }
            }
            if said(&tab) != before {
                draw(&tab);
            }
            let running = tab.list.borrow().as_ref().map(|l| l.iter().any(|e| e.in_progress)).unwrap_or(false);
            glib::timeout_future(std::time::Duration::from_secs(if running { 3 } else { 30 })).await;
            if tab.epoch.get() != g {
                return;
            }
        }
    });
}

fn draw(tab: &Rc<Tab>) {
    util::let_go(&tab.body);
    while let Some(c) = tab.body.first_child() {
        tab.body.remove(&c);
    }
    while let Some(c) = tab.sub.first_child() {
        tab.sub.remove(&c);
    }
    let list = tab.list.borrow().clone();
    let err = tab.error.borrow().clone();
    if let Some(l) = tab.title.first_child().and_downcast::<gtk::Label>() {
        l.set_text(&if err.is_some() && list.is_some() { t("Frigate · offline") } else { t("FRIGATE · EXPORTS") }.to_uppercase());
    }
    let running = list.as_ref().map(|l| l.iter().filter(|e| e.in_progress).count() as i64).unwrap_or(0);
    let status = match &list {
        None => t("Loading…").to_string(),
        Some(_) if running > 0 => pf(running, "{a0} export being made", "{a0} exports being made", &[("a0", &running as &dyn std::fmt::Display)]),
        Some(l) => pf(l.len() as i64, "{a0} export on the server", "{a0} exports on the server", &[("a0", &l.len() as &dyn std::fmt::Display)]),
    };
    tab.sub.append(&util::lines(&status, &["mono", if err.is_some() { "error" } else { "dim-label" }]));
    let Some(list) = list else {
        if let Some(e) = err {
            let l = util::label(&e, &["error"]);
            l.set_margin_top(24);
            tab.body.append(&l);
        } else {
            tab.body.append(&util::spinner());
        }
        return;
    };
    let mut cams: Vec<String> = list.iter().map(|e| e.camera.clone()).collect();
    cams.sort();
    cams.dedup();
    let cur = tab.camera.borrow().clone();
    if cams.len() > 1 {
        let mut chips = vec![];
        let all = util::chip(t("All"), cur.is_none());
        let t2 = tab.clone();
        all.connect_clicked(move |_| {
            t2.camera.replace(None);
            draw(&t2);
        });
        chips.push(all.upcast::<gtk::Widget>());
        for c in cams {
            let ch = util::chip(&session::pretty(&c), cur.as_deref() == Some(c.as_str()));
            let t2 = tab.clone();
            ch.connect_clicked(move |_| {
                t2.camera.replace(Some(c.clone()));
                draw(&t2);
            });
            chips.push(ch.upcast());
        }
        let row = util::chip_row(&chips);
        if let Some(b) = row.child().and_then(|v| v.first_child()) {
            b.set_margin_start(0);
        }
        tab.body.append(&row);
    }
    let shown: Vec<frigate::Export> = list.into_iter().filter(|e| cur.as_ref().map(|c| &e.camera == c).unwrap_or(true)).collect();
    if shown.is_empty() {
        let b = util::vbox(8);
        b.set_margin_top(48);
        let i = gtk::Image::from_icon_name("frigate-video-library-symbolic");
        i.set_pixel_size(40);
        i.add_css_class("dim-label");
        b.append(&i);
        let tl = util::label(t("No exports yet"), &["title-4"]);
        tl.set_xalign(0.5);
        b.append(&tl);
        let bl = util::label(t("In a camera's History, mark a range with the scissors and tap the cloud button, or pick Export on server for an event. Frigate makes the video on the server and it shows up here."), &["dim-label"]);
        bl.set_justify(gtk::Justification::Center);
        bl.set_xalign(0.5);
        b.append(&bl);
        tab.body.append(&b);
        return;
    }
    for e in shown {
        tab.body.append(&export_row(tab, &e));
    }
}

fn export_row(tab: &Rc<Tab>, e: &frigate::Export) -> gtk::Widget {
    let row = util::hbox(14);
    row.add_css_class("list-row");
    let thumb = gtk::Overlay::new();
    let pic = img::picture(true);
    thumb.set_child(Some(&pic));
    let tbox = crate::ui::ratio::RatioBox::fixed(112, 63, &thumb);
    tbox.add_css_class("event-thumb");
    img::load_into(&pic, e.thumb_path.clone());
    if e.in_progress {
        // A still sign: a spinner kept the phone drawing for as long as the export took.
        let i = gtk::Image::from_icon_name("content-loading-symbolic");
        i.add_css_class("on-video");
        i.set_pixel_size(26);
        thumb.add_overlay(&i);
    } else {
        let i = gtk::Image::from_icon_name("media-playback-start-symbolic");
        i.add_css_class("on-video");
        i.set_pixel_size(26);
        thumb.add_overlay(&i);
    }
    row.append(&tbox);
    let col = util::vbox(3);
    col.set_hexpand(true);
    let name = util::label(&if e.name.trim().is_empty() { session::pretty(&e.camera) } else { e.name.clone() }, &["heading"]);
    name.set_lines(2);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    col.append(&name);
    let when = util::label(&format!("{} · {}", session::pretty(&e.camera), if e.date > 0.0 { util::fmt_time(e.date, "%a %e %b %H:%M").replace("  ", " ") } else { String::new() }), &["mono", "caption", "dim-label"]);
    // On more lines rather than without its time.
    when.set_lines(3);
    when.set_ellipsize(gtk::pango::EllipsizeMode::End);
    col.append(&when);
    let busy = tab.busy.borrow().as_deref() == Some(e.id.as_str());
    let dl = if busy { tab.busy_progress.get() } else { None };
    let progress = e.in_progress.then(|| frigate::ExportProgress::of(tab.jobs.borrow().get(&e.id), Some(e), 0.0));
    let st = util::hbox(6);
    st.append(&util::dot(if e.in_progress { "accent-dot" } else { "inactive-dot" }));
    let text = match (dl, &progress) {
        (Some(p), _) => f("Downloading · {a0}\u{a0}%", &[("a0", &((p * 100.0) as i64) as &dyn std::fmt::Display)]),
        (_, Some(p)) => progress_label(p),
        _ => t("Ready").to_string(),
    };
    let sl = util::lines(&text.to_uppercase(), &["ctrl-label", if e.in_progress || dl.is_some() { "accent" } else { "dim-label" }]);
    // The spare width goes to the label: at exactly its natural width the letter-spaced text gets cut.
    sl.set_hexpand(true);
    st.append(&sl);
    col.append(&st);
    if e.in_progress || dl.is_some() {
        let fr = dl.or(match &progress {
            Some(frigate::ExportProgress::Running(f)) => *f,
            _ => None,
        });
        let pb = util::progress(fr);
        pb.set_margin_top(4);
        col.append(&pb);
    }
    row.append(&col);
    if busy {
        row.append(&adw::Spinner::new());
    } else {
        let menu = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(t("More")).css_classes(["flat"]).valign(gtk::Align::Center).build();
        let pop = gtk::Popover::new();
        let pb = util::vbox(2);
        let mut items: Vec<(&str, &str, u8)> = vec![];
        if !e.in_progress {
            items.push(("media-playback-start-symbolic", t("Play"), 0));
            items.push(("folder-download-symbolic", t("Save to gallery"), 1));
            items.push(("frigate-share-symbolic", t("Share"), 2));
        }
        items.push(("document-edit-symbolic", t("Rename"), 3));
        if !e.in_progress {
            items.push(("user-trash-symbolic", t("Delete"), 4));
        }
        for (icon, label, what) in items {
            let b = util::menu_entry(icon, label);
            if what == 4 {
                b.add_css_class("error");
            }
            let (t2, e2, p2) = (tab.clone(), e.clone(), pop.clone());
            b.connect_clicked(move |_| {
                p2.popdown();
                match what {
                    0 => t2.win.push(&player_page(&e2)),
                    1 => download(&t2, &e2, false),
                    2 => download(&t2, &e2, true),
                    3 => rename(&t2, &e2),
                    _ => delete(&t2, &e2),
                }
            });
            pb.append(&b);
        }
        pop.set_child(Some(&pb));
        menu.set_popover(Some(&pop));
        row.append(&menu);
    }
    if !e.in_progress {
        let (t2, e2) = (tab.clone(), e.clone());
        util::clickable(&tbox, move || t2.win.push(&player_page(&e2)));
        let (t2, e2) = (tab.clone(), e.clone());
        util::clickable(&col, move || t2.win.push(&player_page(&e2)));
    }
    row.upcast()
}

fn download(tab: &Rc<Tab>, e: &frigate::Export, share: bool) {
    if tab.busy.borrow().is_some() {
        return;
    }
    tab.busy.replace(Some(e.id.clone()));
    tab.busy_progress.set(None);
    draw(tab);
    util::toast(t("Preparing clip…"));
    let (tab, e) = (tab.clone(), e.clone());
    let (ptx, prx) = async_channel::unbounded::<f64>();
    let t3 = tab.clone();
    rt::spawn_local(async move {
        while let Ok(p) = prx.recv().await {
            t3.busy_progress.set(Some(p));
            draw(&t3);
        }
    });
    rt::spawn_local(async move {
        let progress = move |p: f64| {
            let _ = ptx.try_send(p);
        };
        if share {
            match rt::run(clips::share_export(e, progress)).await {
                Ok(p) => util::share_file(&p),
                Err(err) => util::toast(&f("Clip failed: {a0}", &[("a0", &util::err_text(&err) as &dyn std::fmt::Display)])),
            }
        } else {
            match rt::run(clips::save_export(e, progress)).await {
                Ok(name) => util::toast(&f("Saved {a0} to Videos/FrigateCtrl", &[("a0", &name as &dyn std::fmt::Display)])),
                Err(err) => util::toast(&f("Clip failed: {a0}", &[("a0", &util::err_text(&err) as &dyn std::fmt::Display)])),
            }
        }
        tab.busy.replace(None);
        tab.busy_progress.set(None);
        draw(&tab);
    });
}

fn rename(tab: &Rc<Tab>, e: &frigate::Export) {
    let (tab, id) = (tab.clone(), e.id.clone());
    util::ask_text(t("Rename"), None, t("Name"), &e.name, None, t("Save"), move |name| {
        if name.trim().is_empty() {
            return;
        }
        let (tab, id) = (tab.clone(), id.clone());
        util::act(None, async move { frigate::rename_export(&id, &name).await }, move |_| poll(&tab));
    });
}

fn delete(tab: &Rc<Tab>, e: &frigate::Export) {
    let (tab, id) = (tab.clone(), e.id.clone());
    let name = if e.name.trim().is_empty() { e.id.clone() } else { e.name.clone() };
    util::confirm(t("Delete export?"), Some(&f("{a0} is deleted from the Frigate server. Copies you saved to your phone stay.", &[("a0", &name as &dyn std::fmt::Display)])), t("Delete"), true, move || {
        let (tab, id) = (tab.clone(), id.clone());
        let id2 = id.clone();
        rt::spawn_local(async move {
            match rt::run(async move { frigate::delete_export(&id2).await }).await {
                Ok(()) => {
                    if let Some(l) = tab.list.borrow_mut().as_mut() {
                        l.retain(|x| x.id != id);
                    }
                    draw(&tab);
                    poll(&tab);
                }
                Err(e) => util::toast(&f("Couldn't update: {a0}", &[("a0", &util::err_text(&e) as &dyn std::fmt::Display)])),
            }
        });
    });
}

/// Plays a server export, with the usual controls.
pub fn player_page(e: &frigate::Export) -> adw::NavigationPage {
    let pic = img::picture(false);
    let bar = util::BackBar::new(&if e.name.trim().is_empty() { session::pretty(&e.camera) } else { e.name.clone() });
    bar.subtitle(&session::pretty(&e.camera).to_uppercase());
    let header = bar.hb.clone();
    let video = gtk::Overlay::new();
    video.add_css_class("video-full");
    video.set_child(Some(&pic));
    video.set_vexpand(true);
    let controls = util::hbox(8);
    util::margins(&controls, 8, 16, 16);
    let play = gtk::Button::from_icon_name("media-playback-pause-symbolic");
    play.set_tooltip_text(Some(t("Pause")));
    play.add_css_class("play-button");
    play.add_css_class("small");
    let pos = util::line("0:00", &["mono", "caption"]);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.001);
    scale.set_hexpand(true);
    scale.set_draw_value(false);
    let dur = util::line("0:00", &["mono", "caption", "dim-label"]);
    controls.append(&play);
    controls.append(&pos);
    controls.append(&scale);
    controls.append(&dur);
    let col = util::vbox(0);
    col.append(&video);
    col.append(&controls);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&col));
    let page = adw::NavigationPage::builder().title(t("Exports")).child(&tv).build();
    let Some(player) = Player::new(&pic, true) else { return page };
    player.load(&proxy::local_url(&e.video_path), 0, true);
    let err = util::overlay_chip("", Some("alert-dot"), false);
    err.set_valign(gtk::Align::End);
    err.set_margin_start(8);
    err.set_margin_bottom(8);
    err.set_visible(false);
    let el = err.last_child().and_downcast::<gtk::Label>().unwrap();
    el.set_wrap(true);
    el.set_max_width_chars(40);
    el.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    util::sentence_chip(&err);
    let again = util::again_button();
    err.append(&again);
    video.add_overlay(&err);
    let (p2, e2) = (player.clone(), err.downgrade());
    again.connect_clicked(move |_| {
        if let Some(e2) = e2.upgrade() {
            e2.set_visible(false);
        }
        p2.again();
    });
    let e2 = err.clone();
    player.on_error(move |m| {
        el.set_text(&m.map_or(t("The video stopped.").to_string(), |m| f("Playback error: {a0}", &[("a0", &m as &dyn std::fmt::Display)])));
        e2.set_visible(true);
    });
    let pb = play.clone();
    player.on_playing(move |on| {
        pb.set_icon_name(if on { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        pb.set_tooltip_text(Some(if on { t("Pause") } else { t("Play") }));
    });
    let p2 = player.clone();
    play.connect_clicked(move |_| p2.toggle());
    let p2 = player.clone();
    player.on_eos(move || p2.pause());
    let dragging = Rc::new(Cell::new(false));
    let guard = Rc::new(Cell::new(false));
    // The last known length: a film that is opened again has none for a moment, while the finger still moves.
    let length = Rc::new(Cell::new(None::<i64>));
    let (p2, g2, e2, l2) = (player.clone(), guard.clone(), err.downgrade(), length.clone());
    scale.connect_value_changed(move |s| {
        if g2.get() {
            return;
        }
        if let Some(d) = p2.duration_ms().or(l2.get()) {
            // (After "The video stopped." a jump opens it again. Not after an error: then "Try again" does.)
            if let Some(e2) = e2.upgrade().filter(|_| p2.hangs()) {
                e2.set_visible(false);
            }
            p2.seek((s.value() * d as f64) as i64, true);
        }
    });
    let _ = dragging;
    let fmt = |ms: i64| format!("{}:{:02}", ms / 60000, (ms / 1000) % 60);
    let (p2, sc, pl, dl) = (player.clone(), scale.downgrade(), pos.clone(), dur.clone());
    glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        let Some(sc) = sc.upgrade() else { return glib::ControlFlow::Break };
        if let (Some(p), Some(d)) = (p2.position_ms(), p2.duration_ms()) {
            if d > 0 {
                length.set(Some(d));
                guard.set(true);
                sc.set_value(p as f64 / d as f64);
                guard.set(false);
                pl.set_text(&fmt(p));
                dl.set_text(&fmt(d));
            }
        }
        glib::ControlFlow::Continue
    });
    let p2 = player.clone();
    page.connect_hidden(move |_| p2.pause());
    let p2 = player.clone();
    crate::ui::covered::watch(&page, move || p2.pause(), || {});
    if let Some(w) = Window::current() {
        let (p3, pg) = (player.clone(), page.downgrade());
        w.nav().connect_popped(move |_, popped| {
            if pg.upgrade().as_ref() == Some(popped) {
                p3.stop();
            }
        });
    }
    if let Some(w) = Window::current() {
        w.keep_awake_while_shown(&col);
    }
    page
}

/// A bar above the timeline that follows an export on the server: queued, its percentage while
/// Frigate makes it (0.18+; a moving bar on older versions), then Save to gallery, or why it failed.
pub fn watch_bar(holder: &gtk::Box, id: String, _camera: String) {
    while let Some(c) = holder.first_child() {
        holder.remove(&c);
    }
    let asked = util::now_f();
    let bar = util::vbox(2);
    bar.add_css_class("watch-bar");
    bar.set_margin_start(16);
    bar.set_margin_end(16);
    bar.set_margin_top(4);
    let row = util::hbox(8);
    let col = util::vbox(0);
    col.set_hexpand(true);
    col.append(&util::lines(&t("Export on server").to_uppercase(), &["ctrl-label"]));
    let status = util::label(&progress_label(&frigate::ExportProgress::Unknown), &[]);
    status.set_lines(3);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    col.append(&status);
    row.append(&col);
    let save = util::icon_text_button("folder-download-symbolic", t("Save to gallery"), &["flat", "accent"]);
    save.set_visible(false);
    row.append(&save);
    let close = util::icon_button("window-close-symbolic", t("Close"));
    row.append(&close);
    bar.append(&row);
    let pbox = util::vbox(0);
    pbox.append(&util::progress(None));
    bar.append(&pbox);
    holder.append(&bar);
    let epoch = Rc::new(Cell::new(0u64));
    let (h2, g2) = (holder.clone(), epoch.clone());
    close.connect_clicked(move |_| {
        g2.set(g2.get() + 1);
        while let Some(c) = h2.first_child() {
            h2.remove(&c);
        }
    });
    let item: Rc<RefCell<Option<frigate::Export>>> = Rc::new(RefCell::new(None));
    let saving = Rc::new(Cell::new(false));
    let (it, sv, st, pb2, h2, g3) = (item.clone(), saving.clone(), status.clone(), pbox.clone(), holder.clone(), epoch.clone());
    save.connect_clicked(move |_| {
        let Some(e) = it.borrow().clone() else { return };
        if sv.get() {
            return;
        }
        sv.set(true);
        let (sv, st, pb2, h2, g3) = (sv.clone(), st.clone(), pb2.clone(), h2.clone(), g3.clone());
        let (ptx, prx) = async_channel::unbounded::<f64>();
        let (st2, pb3) = (st.clone(), pb2.clone());
        rt::spawn_local(async move {
            while let Ok(p) = prx.recv().await {
                st2.set_text(&f("Downloading · {a0}\u{a0}%", &[("a0", &((p * 100.0) as i64) as &dyn std::fmt::Display)]));
                while let Some(c) = pb3.first_child() {
                    pb3.remove(&c);
                }
                pb3.append(&util::progress(Some(p)));
            }
        });
        rt::spawn_local(async move {
            match rt::run(clips::save_export(e, move |p| {
                let _ = ptx.try_send(p);
            }))
            .await
            {
                Ok(name) => {
                    util::toast(&f("Saved {a0} to Videos/FrigateCtrl", &[("a0", &name as &dyn std::fmt::Display)]));
                    g3.set(g3.get() + 1);
                    while let Some(c) = h2.first_child() {
                        h2.remove(&c);
                    }
                }
                Err(err) => util::toast(&f("Clip failed: {a0}", &[("a0", &util::err_text(&err) as &dyn std::fmt::Display)])),
            }
            sv.set(false);
        });
    });
    let my = epoch.get();
    rt::spawn_local(async move {
        loop {
            if epoch.get() != my {
                return;
            }
            let id2 = id.clone();
            let known = item.borrow().clone();
            let r = rt::run(async move {
                let job = frigate::export_job(&id2).await;
                let listed = if job.as_ref().map(|j| j.status.eq_ignore_ascii_case("success")).unwrap_or(true) { frigate::exports().await.ok().map(|l| l.into_iter().find(|e| e.id == id2)) } else { Some(known) };
                (job, listed)
            })
            .await;
            if epoch.get() != my {
                return;
            }
            let (job, listed) = r;
            if let Some(l) = listed {
                item.replace(l);
            }
            let p = frigate::ExportProgress::of(job.as_ref(), item.borrow().as_ref(), util::now_f() - asked);
            if !saving.get() {
                match &p {
                    frigate::ExportProgress::Failed(m) => {
                        status.set_text(&m.as_ref().map(|m| f("Export failed: {a0}", &[("a0", m as &dyn std::fmt::Display)])).unwrap_or_else(|| t("Export failed").to_string()));
                        status.add_css_class("error");
                    }
                    other => status.set_text(&progress_label(other)),
                }
                while let Some(c) = pbox.first_child() {
                    pbox.remove(&c);
                }
                if !p.finished() {
                    pbox.append(&util::progress(match &p {
                        frigate::ExportProgress::Running(f) => *f,
                        _ => None,
                    }));
                }
            }
            save.set_visible(p == frigate::ExportProgress::Ready && item.borrow().is_some());
            if p.finished() {
                return;
            }
            glib::timeout_future(std::time::Duration::from_secs(2)).await;
        }
    });
}
