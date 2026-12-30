// SPDX-License-Identifier: GPL-3.0-only
//! Motion search (MotionSearchScreen.kt, Frigate 0.18 and newer): drag a rectangle over the part of
//! the picture you care about, pick how far back to look, and Frigate searches the recordings for
//! moments where that part changed. Tapping a result opens History there.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::frigate;
use crate::data::session;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::window::Window;
use crate::ui::{img, util};

const RANGES: [(&str, &str); 4] = [("1", "Last hour"), ("6", "Last 6 hours"), ("24", "Last 24 hours"), ("72", "Last 3 days")];

struct Ms {
    camera: String,
    rect: Cell<(f64, f64, f64, f64)>,
    hours: Cell<i64>,
    running: Cell<bool>,
    epoch: Cell<u64>,
    job: RefCell<Option<String>>,
    area: gtk::DrawingArea,
    action: gtk::Box,
    results: gtk::Box,
    on_open: Rc<dyn Fn(f64)>,
}

pub fn page(_win: &Window, camera: &str, on_open: Rc<dyn Fn(f64)>) -> adw::NavigationPage {
    let bar = util::BackBar::new(&session::pretty(camera));
    bar.subtitle(&t("Motion search").to_uppercase());
    let header = bar.hb.clone();
    let col = util::vbox(10);
    util::margins(&col, 4, 16, 16);
    // The picture, with the rectangle on top.
    let pic = img::picture(false);
    pic.set_content_fit(gtk::ContentFit::Fill);
    let ov = gtk::Overlay::new();
    ov.set_child(Some(&pic));
    let area = gtk::DrawingArea::new();
    ov.add_overlay(&area);
    let frame = crate::ui::ratio::RatioBox::new(16.0 / 9.0, &ov);
    frame.add_css_class("video-frame");
    col.append(&frame);
    // The picture fills the frame exactly (the frame takes its shape), so a spot is the same spot.
    let fr2 = frame.clone();
    img::refreshing(&pic, frigate::latest_jpg(camera, 480), 0, Some(Rc::new(move |t0| {
        if t0.width() > 0 && t0.height() > 0 {
            fr2.set_ratio(t0.width() as f64 / t0.height() as f64);
        }
    })));
    col.append(&util::label(t("Drag over the part of the picture you care about. Frigate looks through the recordings for moments where that part changed."), &["caption", "dim-label"]));
    let ranges = util::hbox(8);
    col.append(&ranges);
    let action = util::vbox(8);
    col.append(&action);
    let results = util::vbox(8);
    col.append(&results);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    let sc = util::scroll(&col);
    tv.set_content(Some(&sc));
    // The first row under the picture always shows: the picture takes every drag for its rectangle.
    let r2 = ranges.downgrade();
    frame.fit_height(&sc, move || r2.upgrade().map_or(60, |r| r.measure(gtk::Orientation::Vertical, -1).1 + 14));
    let page = adw::NavigationPage::builder().title(t("Motion search")).child(&tv).build();
    let ms = Rc::new(Ms { camera: camera.to_string(), rect: Cell::new((0.25, 0.25, 0.75, 0.75)), hours: Cell::new(6), running: Cell::new(false), epoch: Cell::new(0), job: RefCell::new(None), area: area.clone(), action, results, on_open });
    // Weak: a draw function isn't a signal handler, so closing the screen doesn't drop it (it
    // held the screen's state, which holds the drawing area: neither was ever freed).
    let m2 = Rc::downgrade(&ms);
    area.set_draw_func(move |_, cr, w, h| {
        let Some(m2) = m2.upgrade() else { return };
        let (l, tp, r, b) = m2.rect.get();
        let (w, h) = (w as f64, h as f64);
        let a = crate::theme::accent_rgba();
        let (x, y, rw, rh) = (l.min(r) * w, tp.min(b) * h, (r - l).abs() * w, (b - tp).abs() * h);
        cr.set_source_rgba(a.red() as f64, a.green() as f64, a.blue() as f64, 0.18);
        cr.rectangle(x, y, rw, rh);
        let _ = cr.fill();
        cr.set_source_rgba(a.red() as f64, a.green() as f64, a.blue() as f64, 1.0);
        cr.set_line_width(2.0);
        cr.rectangle(x, y, rw, rh);
        let _ = cr.stroke();
    });
    let drag = gtk::GestureDrag::new();
    let m2 = ms.clone();
    drag.connect_drag_begin(move |g, x, y| {
        if m2.running.get() {
            return;
        }
        g.set_state(gtk::EventSequenceState::Claimed);
        let (w, h) = (m2.area.width().max(1) as f64, m2.area.height().max(1) as f64);
        let (px, py) = ((x / w).clamp(0.0, 1.0), (y / h).clamp(0.0, 1.0));
        m2.rect.set((px, py, px, py));
        m2.area.queue_draw();
    });
    let m2 = ms.clone();
    drag.connect_drag_update(move |g, dx, dy| {
        if m2.running.get() {
            return;
        }
        let Some((sx, sy)) = g.start_point() else { return };
        let (w, h) = (m2.area.width().max(1) as f64, m2.area.height().max(1) as f64);
        let (l, tp, _, _) = m2.rect.get();
        m2.rect.set((l, tp, ((sx + dx) / w).clamp(0.0, 1.0), ((sy + dy) / h).clamp(0.0, 1.0)));
        m2.area.queue_draw();
    });
    let m2 = ms.clone();
    drag.connect_drag_end(move |_, _, _| draw_action(&m2));
    area.add_controller(drag);
    let chips = util::radio_chips(&RANGES.iter().map(|(h, l)| (*h, t(l))).collect::<Vec<_>>(), "6", {
        let m2 = ms.clone();
        move |k| {
            if !m2.running.get() {
                m2.hours.set(k.parse().unwrap_or(6));
            }
        }
    });
    let sr = util::chip_row(&chips);
    if let Some(b) = sr.child().and_then(|v| v.first_child()) {
        b.set_margin_start(0);
    }
    sr.set_hexpand(true); // (without it the row had no width: nobody saw the choices)
    ranges.append(&sr);
    draw_action(&ms);
    // Leaving the screen stops a search that is still running.
    let m2 = ms.clone();
    page.connect_hidden(move |_| stop(&m2));
    page
}

fn too_small(ms: &Ms) -> bool {
    let (l, tp, r, b) = ms.rect.get();
    (r - l).abs() < 0.02 || (b - tp).abs() < 0.02
}

fn draw_action(ms: &Rc<Ms>) {
    while let Some(c) = ms.action.first_child() {
        ms.action.remove(&c);
    }
    if ms.running.get() {
        return;
    }
    let b = util::button(t("Search"), &["suggested-action", "big-button"]);
    b.set_sensitive(!too_small(ms));
    let m2 = ms.clone();
    b.connect_clicked(move |_| start(&m2));
    ms.action.append(&b);
}

fn running_ui(ms: &Rc<Ms>, progress: Option<f64>) {
    while let Some(c) = ms.action.first_child() {
        ms.action.remove(&c);
    }
    if let Some(p) = progress {
        ms.action.append(&util::progress(Some(p)));
    }
    ms.action.append(&util::label(&match progress {
        Some(p) => f("Frigate is searching… {a0}%", &[("a0", &((p * 100.0) as i64).clamp(0, 100) as &dyn std::fmt::Display)]),
        None => t("Frigate is searching…").to_string(),
    }, &["mono", "dim-label"]));
    let stop_b = util::button(t("Stop"), &["big-button"]);
    let m2 = ms.clone();
    stop_b.connect_clicked(move |_| {
        stop(&m2);
        draw_action(&m2);
    });
    ms.action.append(&stop_b);
}

fn stop(ms: &Rc<Ms>) {
    ms.epoch.set(ms.epoch.get() + 1);
    ms.running.set(false);
    if let Some(id) = ms.job.take() {
        let c = ms.camera.clone();
        rt::rt().spawn(async move { frigate::cancel_motion_search(&c, &id).await });
    }
}

fn show_results(ms: &Rc<Ms>, st: &frigate::MotionStatus, error: Option<String>) {
    while let Some(c) = ms.results.first_child() {
        ms.results.remove(&c);
    }
    if let Some(e) = error {
        ms.results.append(&util::label(&e, &["error"]));
    }
    if !st.running() && st.status != "failed" && st.hits.is_empty() {
        ms.results.append(&util::label(t("Nothing changed in that part of the picture."), &["dim-label"]));
    }
    for hit in &st.hits {
        let row = util::hbox(8);
        row.add_css_class("hit-row");
        let tl = util::lines(util::fmt_time(hit.time, "%e %b %Y %H:%M:%S").trim(), &["mono"]);
        tl.set_hexpand(true);
        row.append(&tl);
        row.append(&util::line(&f("{a0}% changed", &[("a0", &(hit.change as i64).clamp(0, 100) as &dyn std::fmt::Display)]), &["mono", "dim-label"]));
        // Large text: under each other. Beside each other the time was cut off.
        if util::large_text() {
            row.set_orientation(gtk::Orientation::Vertical);
        }
        let (m2, at) = (ms.clone(), hit.time);
        util::clickable(&row, move || (m2.on_open)(at));
        ms.results.append(&row);
    }
}

fn start(ms: &Rc<Ms>) {
    if ms.running.get() || too_small(ms) {
        return;
    }
    ms.running.set(true);
    let g = ms.epoch.get() + 1;
    ms.epoch.set(g);
    while let Some(c) = ms.results.first_child() {
        ms.results.remove(&c);
    }
    running_ui(ms, None);
    let ms = ms.clone();
    rt::spawn_local(async move {
        let now = util::now_f();
        let (cam, hours, rect) = (ms.camera.clone(), ms.hours.get(), ms.rect.get());
        let r = rt::run(async move { frigate::start_motion_search(&cam, now - hours as f64 * 3600.0, now, rect).await }).await;
        if ms.epoch.get() != g {
            return;
        }
        let id = match r {
            Ok(id) => id,
            Err(e) => {
                ms.running.set(false);
                draw_action(&ms);
                show_results(&ms, &frigate::MotionStatus { status: "failed".into(), hits: vec![], progress: None, message: None }, Some(util::err_text(&e)));
                return;
            }
        };
        ms.job.replace(Some(id.clone()));
        let started = glib::monotonic_time();
        let mut unreadable = 0;
        loop {
            glib::timeout_future(std::time::Duration::from_millis(1500)).await;
            if ms.epoch.get() != g {
                return;
            }
            let (c, j) = (ms.camera.clone(), id.clone());
            let s = rt::run(async move { frigate::motion_search_status(&c, &j).await }).await;
            if ms.epoch.get() != g {
                return;
            }
            match &s {
                Some(st) => {
                    unreadable = 0;
                    show_results(&ms, st, None);
                    if !st.running() {
                        ms.job.replace(None);
                        ms.running.set(false);
                        draw_action(&ms);
                        if st.status == "failed" {
                            show_results(&ms, st, Some(st.message.clone().unwrap_or_else(|| t("The motion search failed").to_string())));
                        }
                        return;
                    }
                    running_ui(&ms, st.progress);
                }
                None => unreadable += 1,
            }
            // An answer that can't be read again and again, or a search that runs far too long: stop.
            if unreadable >= 10 || glib::monotonic_time() - started > 30 * 60 * 1_000_000 {
                stop(&ms);
                draw_action(&ms);
                show_results(&ms, &frigate::MotionStatus { status: "failed".into(), hits: vec![], progress: None, message: None }, Some(t("The motion search failed").to_string()));
                return;
            }
        }
    });
}
