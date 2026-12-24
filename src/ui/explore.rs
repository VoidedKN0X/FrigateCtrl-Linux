// SPDX-License-Identifier: GPL-3.0-only
//! Explore (ExploreScreen.kt): Frigate's tracked objects (every person, car, … it followed), newest
//! first, filtered by camera, object and time, and searched by description when the server has
//! semantic search on. Tapping one shows its snapshot and details, and opens History at that moment.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

use crate::api::frigate;
use crate::data::session;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::home::tab_title;
use crate::ui::window::Window;
use crate::ui::{img, util};

const RANGES: [(i64, &str); 4] = [(24, "24 hours"), (24 * 7, "7 days"), (24 * 30, "30 days"), (0, "All time")];

/// A cat gets a paw print.
fn pretty_label(l: &str) -> String {
    let s = session::pretty(l);
    if l == "cat" { format!("{s} 🐾") } else { s }
}

struct Ex {
    win: Window,
    filter: RefCell<frigate::ExploreFilter>,
    cameras: RefCell<Vec<String>>,
    labels: RefCell<Vec<String>>,
    /// The recognised names and number plates the server knows, each a filter when there are any.
    names: RefCell<Vec<String>>,
    plates: RefCell<Vec<String>>,
    /// The way to the face library, on a server that recognises faces.
    faces: gtk::Box,
    items: RefCell<Option<Vec<frigate::Tracked>>>,
    error: RefCell<Option<String>>,
    more: Cell<bool>,
    loading_more: Cell<bool>,
    epoch: Cell<u64>,
    search: gtk::SearchEntry,
    chips: gtk::Box,
    body: gtk::Box,
    /// "Show older ones", under the last row.
    older: RefCell<Option<gtk::Button>>,
}

/// Rows built at once: at first, and then in every frame until the list is complete.
const FIRST_ROWS: usize = 12;
const ROWS_A_FRAME: usize = 2;
/// A server with hundreds of names or plates still gets a row you can scroll through.
const MAX_FILTER_CHIPS: usize = 60;

pub fn view(win: &Window) -> gtk::Widget {
    let col = util::vbox(10);
    util::margins(&col, 0, 20, 104);
    let (title, _) = tab_title(t("Tracked objects"), t("Explore"));
    col.append(&title);
    let faces = util::vbox(0);
    faces.set_visible(false);
    let g = util::group(None);
    let w = win.clone();
    g.add(&util::nav_row(Some("frigate-face-symbolic"), t("Faces"), Some(t("The people Frigate recognises")), move || w.open_route("faces")));
    faces.append(&g);
    col.append(&faces);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(t("Describe what you are looking for")));
    search.set_visible(false);
    col.append(&search);
    let chips = util::vbox(8);
    col.append(&chips);
    let body = util::vbox(0);
    col.append(&body);
    let scroll = util::scroll(&util::clamp(&col));
    let ex = Rc::new(Ex {
        win: win.clone(),
        filter: RefCell::new(frigate::ExploreFilter { hours: 24, ..Default::default() }),
        cameras: RefCell::new(vec![]),
        labels: RefCell::new(vec![]),
        names: RefCell::new(vec![]),
        plates: RefCell::new(vec![]),
        faces,
        items: RefCell::new(None),
        error: RefCell::new(None),
        more: Cell::new(false),
        loading_more: Cell::new(false),
        epoch: Cell::new(0),
        search: search.clone(),
        chips,
        body,
        older: RefCell::new(None),
    });
    let e2 = ex.clone();
    search.connect_activate(move |s| {
        e2.filter.borrow_mut().query = s.text().trim().chars().take(200).collect();
        load(&e2, false);
    });
    let e2 = ex.clone();
    search.connect_stop_search(move |s| {
        s.set_text("");
        e2.filter.borrow_mut().query.clear();
        load(&e2, false);
    });
    draw_chips(&ex);
    let e2 = ex.clone();
    rt::spawn_local(async move {
        let (cams, labels, names, plates) = rt::run(async {
            let cams = frigate::cameras().await.map(|l| l.into_iter().filter(|c| c.enabled).map(|c| c.name).collect::<Vec<_>>()).unwrap_or_default();
            let (labels, names, plates) = tokio::join!(frigate::labels(), frigate::sub_labels(), frigate::plates());
            (cams, labels, names, plates)
        })
        .await;
        e2.cameras.replace(cams);
        e2.labels.replace(labels);
        e2.names.replace(names);
        e2.plates.replace(plates);
        e2.faces.set_visible(frigate::face_recognition());
        e2.search.set_visible(frigate::semantic_search());
        draw_chips(&e2);
    });
    load(&ex, false);
    let e2 = ex.clone();
    crate::ui::pull::on_pull(&scroll, move || load(&e2, true));
    let e2 = ex.clone();
    util::on_near_end(&scroll, move || load_more(&e2));
    scroll.upcast()
}

fn chip_line(ex: &Rc<Ex>, options: Vec<(Option<String>, String)>, current: Option<String>, set: impl Fn(&mut frigate::ExploreFilter, Option<String>) + 'static) -> gtk::ScrolledWindow {
    let set = Rc::new(set);
    let mut chips = vec![];
    for (val, label) in options {
        let c = util::chip(&label, val == current);
        let (e2, s2, cur) = (ex.clone(), set.clone(), current.clone());
        c.connect_clicked(move |_| {
            // Tapping the chosen one again goes back to all.
            let v = if val.is_some() && val == cur { None } else { val.clone() };
            s2(&mut e2.filter.borrow_mut(), v);
            draw_chips(&e2);
            load(&e2, false);
        });
        chips.push(c.upcast::<gtk::Widget>());
    }
    let row = util::chip_row(&chips);
    if let Some(b) = row.child().and_then(|v| v.first_child()) {
        b.set_margin_start(0);
    }
    row
}

fn draw_chips(ex: &Rc<Ex>) {
    while let Some(c) = ex.chips.first_child() {
        ex.chips.remove(&c);
    }
    let fl = ex.filter.borrow().clone();
    let ranges: Vec<(Option<String>, String)> = RANGES.iter().map(|(h, l)| (Some(h.to_string()), t(l).to_string())).collect();
    ex.chips.append(&chip_line(ex, ranges, Some(fl.hours.to_string()), |f, v| f.hours = v.and_then(|x| x.parse().ok()).unwrap_or(24)));
    let cams = ex.cameras.borrow().clone();
    if cams.len() > 1 {
        let mut o = vec![(None, t("All cameras").to_string())];
        o.extend(cams.iter().map(|c| (Some(c.clone()), session::pretty(c))));
        ex.chips.append(&chip_line(ex, o, fl.camera.clone(), |f, v| f.camera = v));
    }
    let labels = ex.labels.borrow().clone();
    if !labels.is_empty() {
        let mut o = vec![(None, t("All objects").to_string())];
        o.extend(labels.iter().map(|l| (Some(l.clone()), pretty_label(l))));
        ex.chips.append(&chip_line(ex, o, fl.label.clone(), |f, v| f.label = v));
    }
    let known = |all: &'static str, list: &[String]| {
        let mut o = vec![(None, all.to_string())];
        o.extend(list.iter().take(MAX_FILTER_CHIPS).map(|n| (Some(n.clone()), n.clone())));
        o
    };
    if !ex.names.borrow().is_empty() {
        ex.chips.append(&chip_line(ex, known(t("Everyone"), &ex.names.borrow()), fl.name.clone(), |f, v| f.name = v));
    }
    if !ex.plates.borrow().is_empty() {
        ex.chips.append(&chip_line(ex, known(t("All plates"), &ex.plates.borrow()), fl.plate.clone(), |f, v| f.plate = v));
    }
}

fn load(ex: &Rc<Ex>, refreshing: bool) {
    let g = ex.epoch.get() + 1;
    ex.epoch.set(g);
    ex.loading_more.set(false);
    if !refreshing {
        ex.items.replace(None);
    }
    let had_error = ex.error.replace(None).is_some();
    // A refresh leaves the list as it is until the new one is there.
    if !refreshing || had_error || ex.items.borrow().as_ref().is_none_or(Vec::is_empty) {
        draw(ex);
    }
    let fl = ex.filter.borrow().clone();
    let e2 = ex.clone();
    rt::spawn_local(async move {
        let f2 = fl.clone();
        let r = rt::run(async move { frigate::tracked(&f2, None).await }).await;
        if e2.epoch.get() != g {
            return;
        }
        match r {
            Ok(page) => {
                // A text search gives its best matches in one go; the plain list continues in pages.
                e2.more.set(page.len() >= frigate::EXPLORE_PAGE && (fl.query.trim().is_empty() || !frigate::semantic_search()));
                e2.items.replace(Some(page));
            }
            Err(err) => {
                e2.error.replace(Some(util::err_text(&err)));
                if e2.items.borrow().is_none() {
                    e2.items.replace(Some(vec![]));
                }
            }
        }
        draw(&e2);
    });
}

fn load_more(ex: &Rc<Ex>) {
    if !ex.more.get() || ex.loading_more.get() {
        return;
    }
    let Some(last) = ex.items.borrow().as_ref().and_then(|l| l.iter().map(|o| o.start).min_by(|a, b| a.total_cmp(b))) else { return };
    ex.loading_more.set(true);
    if let Some(b) = ex.older.borrow().as_ref() {
        b.set_label(t("Loading…"));
    }
    let fl = ex.filter.borrow().clone();
    let g = ex.epoch.get();
    let e2 = ex.clone();
    rt::spawn_local(async move {
        let r = rt::run(async move { frigate::tracked(&fl, Some(last)).await }).await;
        if e2.epoch.get() != g {
            return;
        }
        let from = e2.items.borrow().as_ref().map(Vec::len).unwrap_or(0);
        match r {
            Ok(page) => {
                e2.more.set(page.len() >= frigate::EXPLORE_PAGE);
                if let Some(l) = e2.items.borrow_mut().as_mut() {
                    let known: std::collections::HashSet<String> = l.iter().map(|o| o.id.clone()).collect();
                    l.extend(page.into_iter().filter(|o| !known.contains(&o.id)));
                }
            }
            Err(_) => e2.more.set(false),
        }
        add_rows(&e2, from);
    });
}

fn time_text(s: f64) -> String {
    util::fmt_time(s, "%e %b %Y, %H:%M").trim().to_string()
}

fn draw(ex: &Rc<Ex>) {
    while let Some(c) = ex.body.first_child() {
        ex.body.remove(&c);
    }
    ex.older.replace(None);
    let items = ex.items.borrow().clone();
    let Some(list) = items else {
        ex.body.append(&util::spinner());
        return;
    };
    if let (Some(e), true) = (ex.error.borrow().clone(), list.is_empty()) {
        let b = util::vbox(12);
        b.set_margin_top(24);
        b.append(&util::label(&e, &["dim-label"]));
        let r = util::button(t("Retry"), &["suggested-action", "big-button"]);
        let e2 = ex.clone();
        r.connect_clicked(move |_| load(&e2, false));
        b.append(&r);
        ex.body.append(&b);
        return;
    }
    if list.is_empty() {
        let l = util::label(if ex.filter.borrow().query.trim().is_empty() { t("Nothing was tracked in this period.") } else { t("Nothing matches that search.") }, &["dim-label"]);
        l.set_margin_top(24);
        ex.body.append(&l);
        return;
    }
    for o in list.iter().take(FIRST_ROWS) {
        ex.body.append(&object_row(ex, o));
    }
    if ex.more.get() {
        let b = util::button(t("Show older ones"), &["big-button"]);
        b.set_margin_top(12);
        let e2 = ex.clone();
        b.connect_clicked(move |_| load_more(&e2));
        ex.body.append(&b);
        ex.older.replace(Some(b));
    }
    // (No older page while these rows are still coming.)
    ex.loading_more.set(true);
    add_rows(ex, FIRST_ROWS);
}

/// Adds the rows from `from` on, a few in every frame: a page of 50 at once held a scroll up for
/// a tenth of a second.
fn add_rows(ex: &Rc<Ex>, from: usize) {
    let (g, next, weak) = (ex.epoch.get(), Cell::new(from), Rc::downgrade(ex));
    ex.body.add_tick_callback(move |body, _| {
        let Some(ex) = weak.upgrade() else { return gtk::glib::ControlFlow::Break };
        // Another list took this one's place.
        if ex.epoch.get() != g {
            return gtk::glib::ControlFlow::Break;
        }
        let some: Vec<frigate::Tracked> = ex.items.borrow().as_ref().map(|l| l.iter().skip(next.get()).take(ROWS_A_FRAME).cloned().collect()).unwrap_or_default();
        let older = ex.older.borrow().clone();
        for o in &some {
            let row = object_row(&ex, o);
            match &older {
                Some(b) => row.insert_before(body, Some(b)),
                None => body.append(&row),
            }
        }
        next.set(next.get() + some.len());
        if !some.is_empty() {
            return gtk::glib::ControlFlow::Continue;
        }
        ex.loading_more.set(false);
        if let Some(b) = older {
            b.set_label(t("Show older ones"));
            b.set_visible(ex.more.get());
        }
        gtk::glib::ControlFlow::Break
    });
}

fn object_row(ex: &Rc<Ex>, o: &frigate::Tracked) -> gtk::Widget {
    let row = util::hbox(14);
    row.add_css_class("list-row");
    let pic = img::picture(true);
    let thumb = crate::ui::ratio::RatioBox::fixed(72, 72, &pic);
    thumb.add_css_class("object-thumb");
    img::load_into(&pic, Some(frigate::event_thumbnail(&o.id)));
    row.append(&thumb);
    let col = util::vbox(3);
    col.set_hexpand(true);
    col.set_valign(gtk::Align::Center);
    let mut name = pretty_label(&o.label);
    for s in o.known_as() {
        name = format!("{name} · {s}");
    }
    col.append(&util::line(&name, &["heading"]));
    col.append(&util::line(&session::pretty(&o.camera), &["mono", "caption", "dim-label"]));
    let mut parts = vec![time_text(o.start)];
    if let Some(s) = o.score {
        parts.push(f("{a0}%", &[("a0", &((s * 100.0) as i64).clamp(0, 100) as &dyn std::fmt::Display)]));
    }
    if o.end.is_none() {
        parts.push(t("Still going on").to_string());
    }
    col.append(&util::line(&parts.join(t(" · ")), &["mono", "caption", "dim-label"]));
    row.append(&col);
    let (e2, o2) = (ex.clone(), o.clone());
    util::clickable(&row, move || object_sheet(&e2, &o2));
    row.upcast()
}

fn detail(name: &str, value: &str) -> gtk::Box {
    let r = util::hbox(8);
    let n = util::label(&name.to_uppercase(), &["ctrl-label"]);
    n.set_size_request(110, -1);
    n.set_valign(gtk::Align::Start);
    r.append(&n);
    let v = util::label(value, &["mono"]);
    v.set_hexpand(true);
    v.set_selectable(true);
    r.append(&v);
    r
}

/// A tracked object's snapshot and details, and the way into History at that moment.
fn object_sheet(ex: &Rc<Ex>, o: &frigate::Tracked) {
    let d = adw::Dialog::new();
    let mut name = pretty_label(&o.label);
    for s in o.known_as() {
        name = format!("{name} · {s}");
    }
    d.set_title(&name);
    let col = util::vbox(10);
    util::margins(&col, 4, 20, 20);
    if o.has_snapshot {
        let pic = img::picture(false);
        let fr = util::video_frame(&pic);
        img::load_into(&pic, Some(frigate::event_snapshot(&o.id, 720)));
        col.append(&fr);
    }
    col.append(&detail(t("Camera"), &session::pretty(&o.camera)));
    col.append(&detail(t("Started"), &time_text(o.start)));
    col.append(&detail(t("Ended"), &o.end.map(time_text).unwrap_or_else(|| t("Still going on").to_string())));
    if let Some(s) = o.score {
        col.append(&detail(t("Confidence"), &f("{a0}%", &[("a0", &((s * 100.0) as i64).clamp(0, 100) as &dyn std::fmt::Display)])));
    }
    if !o.zones.is_empty() {
        col.append(&detail(t("Zones"), &o.zones.iter().map(|z| pretty_label(z)).collect::<Vec<_>>().join(t(" · "))));
    }
    if let Some(desc) = &o.description {
        let l = util::label(desc, &[]);
        l.set_selectable(true);
        col.append(&l);
    }
    let b = util::icon_text_button("document-open-recent-symbolic", t("Open in History"), &["suggested-action", "big-button"]);
    let (w, cam, at, d2) = (ex.win.clone(), o.camera.clone(), o.start, d.clone());
    b.connect_clicked(move |_| {
        d2.close();
        w.open_route(&format!("review:{cam}:{at}"));
    });
    col.append(&b);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&util::sheet_bar(&d, ""));
    tv.set_content(Some(&util::scroll(&col)));
    d.set_child(Some(&tv));
    d.set_content_height(680);
    util::present(&d);
}
