// SPDX-License-Identifier: GPL-3.0-only
//! System health (HealthScreen.kt): Frigate's /api/stats every 5 seconds — detection fps in the hero
//! card, CPU, GPU and memory, detector speed, disk usage (and per camera), and each camera's fps.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serde_json::Value;

use crate::api::{J, frigate};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::home::tab_title;
use crate::ui::util;
use crate::ui::window::Window;

/// Accepts 12.3, "12.3", "12.3%": Frigate reports some percentages as strings.
fn pct(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_end_matches('%').trim().parse().ok(),
        _ => None,
    }
}

fn size(mb: f64) -> String {
    if mb >= 1024.0 * 1024.0 {
        format!("{} TB", format!("{:.2}", mb / 1024.0 / 1024.0).replace('.', if matches!(crate::i18n::lang(), "en") { "." } else { "," }))
    } else if mb >= 1024.0 {
        format!("{} GB", util::fmt1(mb / 1024.0))
    } else {
        format!("{mb:.0} MB")
    }
}

/// Uptime in short units: 14d 2h, 5h 3m, 12m.
fn duration(sec: i64) -> String {
    let (d, h, m) = (sec / 86400, (sec % 86400) / 3600, (sec % 3600) / 60);
    let (ud, uh, um) = match crate::i18n::lang() {
        "nl" => ("d", "u", "m"),
        "fr" => ("j", "h", "min"),
        "de" => ("T", "Std.", "Min."),
        _ => ("d", "h", "m"),
    };
    if d > 0 {
        format!("{d}{ud} {h}{uh}")
    } else if h > 0 {
        format!("{h}{uh} {m}{um}")
    } else {
        format!("{m}{um}")
    }
}

struct Health {
    stats: RefCell<Option<Value>>,
    storage: RefCell<Option<Value>>,
    error: RefCell<Option<String>>,
    epoch: Cell<u64>,
    title: gtk::Box,
    sub: gtk::Box,
    body: gtk::Box,
}

pub fn view(_win: &Window) -> gtk::Widget {
    let col = util::vbox(10);
    util::margins(&col, 0, 20, 104);
    let (title, sub) = tab_title(t("Frigate · connecting"), t("System health"));
    col.append(&title);
    let body = util::vbox(10);
    col.append(&body);
    let scroll = util::scroll(&util::clamp(&col));
    let h = Rc::new(Health { stats: RefCell::new(None), storage: RefCell::new(None), error: RefCell::new(None), epoch: Cell::new(0), title, sub, body });
    draw(&h);
    let h2 = h.clone();
    // Polls only while on screen (not behind another app either).
    {
        let h3 = h2.clone();
        util::on_screen(&scroll, move |on| if on { poll(&h3) } else { h3.epoch.set(h3.epoch.get() + 1) });
    }
    let h2 = h.clone();
    scroll.connect_unmap(move |_| h2.epoch.set(h2.epoch.get() + 1));
    scroll.upcast()
}

fn poll(h: &Rc<Health>) {
    let g = h.epoch.get() + 1;
    h.epoch.set(g);
    let h = h.clone();
    rt::spawn_local(async move {
        let mut n = 0u32;
        loop {
            let want_storage = n % 6 == 0;
            n += 1;
            let r = rt::run(async move {
                let s = frigate::stats().await;
                // Slower to compute: every 30 s.
                let st = if want_storage { frigate::recording_storage().await } else { None };
                (s, st)
            })
            .await;
            util::at_rest(&h.body).await;
            if h.epoch.get() != g {
                return;
            }
            match r.0 {
                Ok(s) => {
                    h.stats.replace(Some(s));
                    h.error.replace(None);
                }
                Err(e) => {
                    h.error.replace(Some(util::err_text(&e)));
                }
            }
            if r.1.is_some() {
                h.storage.replace(r.1);
            }
            draw(&h);
            glib::timeout_future_seconds(5).await;
            if h.epoch.get() != g {
                return;
            }
        }
    });
}

fn card(title: Option<&str>) -> gtk::Box {
    let c = util::card(10);
    c.add_css_class("padded-card");
    if let Some(t0) = title {
        c.append(&util::section_label(t0));
    }
    c
}

fn stat_row(label: &str, value: &str, warn: bool) -> gtk::Box {
    let r = util::hbox(10);
    r.set_size_request(-1, 36);
    let mut c = label.chars();
    let label = c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    let l = util::line(&label, &["stat-name"]);
    l.set_hexpand(true);
    r.append(&l);
    r.append(&util::line(value, &["mono", if warn { "detection-text" } else { "dim-label" }]));
    r.append(&util::dot(if warn { "detection-dot" } else { "accent-dot" }));
    r
}

fn meter(label: &str, percent: Option<f64>, detail: Option<String>) -> Option<gtk::Box> {
    let p = percent?.clamp(0.0, 100.0);
    let b = util::vbox(6);
    let top = util::hbox(8);
    let l = util::line(label, &["stat-name"]);
    l.set_hexpand(true);
    top.append(&l);
    top.append(&util::line(&detail.unwrap_or_else(|| format!("{} %", util::fmt1(p))), &["mono", "dim-label"]));
    b.append(&top);
    let bar = gtk::LevelBar::for_interval(0.0, 100.0);
    bar.set_value(p);
    bar.add_css_class("meter");
    bar.add_css_class(if p >= 90.0 { "high" } else if p >= 75.0 { "mid" } else { "low" });
    b.append(&bar);
    Some(b)
}

fn draw(h: &Rc<Health>) {
    util::let_go(&h.body);
    while let Some(c) = h.body.first_child() {
        h.body.remove(&c);
    }
    while let Some(c) = h.sub.first_child() {
        h.sub.remove(&c);
    }
    let stats = h.stats.borrow().clone();
    let err = h.error.borrow().clone();
    let label = match (&err, &stats) {
        (Some(_), Some(_)) => t("Frigate · offline"),
        (_, None) => t("Frigate · connecting"),
        _ => t("Frigate · live"),
    };
    if let Some(l) = h.title.first_child().and_downcast::<gtk::Label>() {
        l.set_text(&label.to_uppercase());
    }
    let status = match (&err, &stats) {
        (Some(_), Some(_)) => t("Offline · showing last data"),
        (_, None) => t("Loading…"),
        _ => t("Live · refreshes every 5 s"),
    };
    h.sub.append(&util::line(status, &["mono", if err.is_some() { "error" } else { "dim-label" }]));
    let Some(s) = stats else {
        match err {
            Some(e) => {
                let l = util::label(&e, &["error"]);
                l.set_margin_top(24);
                h.body.append(&l);
            }
            None => h.body.append(&util::spinner()),
        }
        return;
    };
    let service = s.o("service");
    // The hero: detection fps, the number that says whether Frigate is keeping up.
    let version = service.s("version").unwrap_or_default();
    let latest = service.s("latest_version").unwrap_or_default();
    let hero = util::vbox(4);
    let n = gtk::Label::new(Some(&util::fmt1(s.d("detection_fps").unwrap_or(0.0))));
    n.set_xalign(0.0);
    n.add_css_class("hero-number");
    hero.append(&n);
    hero.append(&util::line(&f("Up {a0}", &[("a0", &duration(service.i("uptime")) as &dyn std::fmt::Display)]), &["mono", "on-accent"]));
    if !latest.is_empty() && latest != "disabled" && !version.is_empty() && !version.starts_with(&latest) && latest.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        let r = util::hbox(6);
        r.append(&gtk::Image::from_icon_name("software-update-available-symbolic"));
        r.append(&util::label(&f("Frigate {a0} is available", &[("a0", &latest as &dyn std::fmt::Display)]), &["heading", "on-accent"]));
        hero.append(&r);
    }
    h.body.append(&util::hero(t("Detection fps"), &f("Frigate {a0}", &[("a0", &version.split('-').next().unwrap_or("") as &dyn std::fmt::Display)]), &hero));
    let pair = util::hbox(10);
    pair.set_homogeneous(true);
    for (l, v) in [(t("Camera fps"), s.d("camera_fps").unwrap_or(0.0)), (t("Skipped"), s.d("skipped_fps").unwrap_or(0.0))] {
        let c = card(Some(l));
        c.append(&util::line(&util::fmt1(v), &["stat-big"]));
        pair.append(&c);
    }
    h.body.append(&pair);
    // System.
    let system = s.o("cpu_usages").o("frigate.full_system");
    let gpus = s.o("gpu_usages");
    if system.is_object() || gpus.is_object() {
        let c = card(Some(t("System")));
        if system.is_object() {
            if let Some(m) = meter("CPU", pct(system.get("cpu")), None) {
                c.append(&m);
            }
            if let Some(m) = meter(t("Memory"), pct(system.get("mem")), None) {
                c.append(&m);
            }
        }
        if let Some(g) = gpus.as_object() {
            for (name, v) in g {
                if let Some(m) = meter(&f("{a0} GPU", &[("a0", name as &dyn std::fmt::Display)]), pct(v.get("gpu")), None) {
                    c.append(&m);
                }
                if v.get("mem").is_some() {
                    if let Some(m) = meter(&f("{a0} memory", &[("a0", name as &dyn std::fmt::Display)]), pct(v.get("mem")), None) {
                        c.append(&m);
                    }
                }
            }
        }
        // Only with a value under its title: right after a start Frigate has none yet.
        if c.first_child() != c.last_child() {
            h.body.append(&c);
        }
    }
    // Detectors.
    if let Some(dets) = s.o("detectors").as_object().filter(|d| !d.is_empty()) {
        let c = card(Some(t("Detectors")));
        for (name, d) in dets {
            let speed = d.d("inference_speed");
            let temp = d.d("temperature");
            let mut parts = vec![];
            if let Some(sp) = speed {
                parts.push(format!("{} ms", util::fmt1(sp)));
            }
            if let Some(tp) = temp {
                parts.push(format!("{} °C", util::fmt1(tp)));
            }
            c.append(&stat_row(name, &parts.join(t(" · ")), speed.map(|x| x > 100.0).unwrap_or(false)));
        }
        c.append(&util::label(t("Inference time per frame — lower is better. Above ~100 ms detection may fall behind."), &["caption", "dim-label"]));
        h.body.append(&c);
    }
    // Storage.
    let disks = service.o("storage");
    if disks.is_object() {
        let c = card(Some(t("Storage")));
        if service.b("retention_unmet") {
            let r = util::hbox(6);
            r.add_css_class("alert-text");
            r.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
            r.append(&util::label(t("Recordings are being deleted early because the disk is full"), &["alert-text"]));
            c.append(&r);
        }
        for (path, label) in [("/media/frigate/recordings", t("Recordings")), ("/media/frigate/clips", t("Clips & snapshots")), ("/tmp/cache", t("Cache"))] {
            let d = disks.o(path);
            let (total, used) = (d.d("total").unwrap_or(0.0), d.d("used").unwrap_or(0.0));
            if total > 0.0 {
                if let Some(m) = meter(label, Some(used / total * 100.0), Some(f("{a0} of {a1}", &[("a0", &size(used) as &dyn std::fmt::Display), ("a1", &size(total) as &dyn std::fmt::Display)]))) {
                    c.append(&m);
                }
            }
        }
        if let Some(st) = h.storage.borrow().as_ref().and_then(|v| v.as_object().cloned()) {
            let mut rows: Vec<(String, f64, Option<f64>)> = st.iter().filter_map(|(cam, v)| Some((cam.clone(), v.d("usage")?, v.d("bandwidth")))).filter(|r| r.1 > 0.0).collect();
            rows.sort_by(|a, b| b.1.total_cmp(&a.1));
            if !rows.is_empty() {
                c.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                c.append(&util::section_label(t("Recordings per camera")));
                for (cam, mb, bw) in rows {
                    let v = match bw {
                        Some(b) => f("{a0} · {a1}/h", &[("a0", &size(mb) as &dyn std::fmt::Display), ("a1", &size(b) as &dyn std::fmt::Display)]),
                        None => size(mb),
                    };
                    c.append(&stat_row(&cam.replace('_', " "), &v, false));
                }
            }
        }
        h.body.append(&c);
    }
    // Cameras.
    if let Some(cams) = s.o("cameras").as_object().filter(|c| !c.is_empty()) {
        let c = card(Some(t("Cameras")));
        for (name, v) in cams {
            let fps = v.d("camera_fps").unwrap_or(0.0);
            let det = v.d("detection_fps").unwrap_or(0.0);
            let skipped = v.d("skipped_fps").unwrap_or(0.0);
            let quality = v.s("connection_quality").unwrap_or_default();
            let mut parts = vec![format!("{} fps", util::fmt1(fps)), f("detect {a0}", &[("a0", &util::fmt1(det) as &dyn std::fmt::Display)])];
            if skipped > 0.0 {
                parts.push(f("skipped {a0}", &[("a0", &util::fmt1(skipped) as &dyn std::fmt::Display)]));
            }
            if !quality.is_empty() {
                parts.push(quality.clone());
            }
            c.append(&stat_row(&name.replace('_', " "), &parts.join(t(" · ")), fps <= 0.0 || skipped > 0.0 || quality.eq_ignore_ascii_case("poor")));
        }
        h.body.append(&c);
    }
}
