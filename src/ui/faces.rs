// SPDX-License-Identifier: GPL-3.0-only
//! Frigate's face library (FacesScreen.kt): the people it recognises with the pictures it learnt them
//! from, and the faces it saw lately, which you can give a name. Everything here is the server's own
//! library; nothing is kept on the phone.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

use crate::api::faces::{self, Attempt, Library};
use crate::i18n::{f, pf, t};
use crate::rt;
use crate::ui::window::Window;
use crate::ui::{img, util};

const COLUMNS: usize = 3;
/// Pictures shown at first, and added each time the end comes near.
const TILES: usize = 30;

struct Faces {
    win: Window,
    lib: RefCell<Option<Library>>,
    error: RefCell<Option<String>>,
    /// A change is on its way to the server.
    busy: Cell<bool>,
    over: gtk::Box,
    add: gtk::Button,
    /// How many of the faces seen lately are shown.
    shown: Cell<usize>,
    person: RefCell<Option<PersonPage>>,
}

struct PersonPage {
    name: String,
    page: adw::NavigationPage,
    bar: util::BackBar,
    count: gtk::Label,
    delete: gtk::Button,
    body: gtk::Box,
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let over = util::vbox(10);
    util::margins(&over, 4, 20, 24);
    let scroll = util::scroll(&util::clamp(&over));
    let (page, bar) = util::page(t("Faces"), &scroll);
    let add = util::square("contact-new-symbolic", t("Add a person"));
    add.set_visible(false);
    bar.pack_end(&add);
    let s = Rc::new(Faces { win: win.clone(), lib: RefCell::new(None), error: RefCell::new(None), busy: Cell::new(false), over, add: add.clone(), shown: Cell::new(TILES), person: RefCell::new(None) });
    let s2 = s.clone();
    add.connect_clicked(move |_| {
        let s3 = s2.clone();
        name_dialog(&s2, t("Add a person"), "", move |name| change(&s3, async move { faces::create(&name).await }, || {}));
    });
    let s2 = s.clone();
    crate::ui::pull::on_pull(&scroll, move || load(&s2));
    let s2 = s.clone();
    util::on_near_end(&scroll, move || {
        let all = s2.lib.borrow().as_ref().map_or(0, |l| l.attempts.len());
        if s2.shown.get() < all {
            s2.shown.set(s2.shown.get() + TILES);
            draw_overview(&s2);
        }
    });
    draw_overview(&s);
    load(&s);
    page
}

fn load(s: &Rc<Faces>) {
    let s = s.clone();
    rt::spawn_local(async move {
        let r = rt::run(faces::library()).await;
        if s.busy.get() {
            return; // The change reads the library again itself.
        }
        match r {
            Ok(lib) => {
                s.lib.replace(Some(lib));
                s.error.replace(None);
            }
            Err(e) => {
                s.error.replace(Some(util::err_text(&e)));
            }
        }
        draw(&s);
    });
}

/// Runs a change on the server, then reads the library again; a refusal is shown as the server worded it.
fn change(s: &Rc<Faces>, fut: impl Future<Output = anyhow::Result<()>> + Send + 'static, done: impl FnOnce() + 'static) {
    if s.busy.replace(true) {
        return;
    }
    let s = s.clone();
    rt::spawn_local(async move {
        let r = rt::run(fut).await;
        // Also after a refusal: half of it may have been done.
        if let Ok(lib) = rt::run(faces::library()).await {
            s.lib.replace(Some(lib));
        }
        s.busy.set(false);
        let error = match r {
            Ok(()) => {
                done();
                None
            }
            Err(e) if crate::api::code_of(&e) == 401 => Some(util::err_text(&e)),
            Err(e) => Some(f("Frigate didn't do that: {reason}", &[("reason", &util::err_text(&e))])),
        };
        s.error.replace(error);
        draw(&s);
    });
}

fn draw(s: &Rc<Faces>) {
    draw_overview(s);
    draw_person(s);
}

fn empty(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
        crate::ui::release::removed(&c);
    }
}

fn error_line(s: &Faces, b: &gtk::Box) {
    if let Some(e) = s.error.borrow().as_ref() {
        b.append(&util::label(e, &["error"]));
    }
}

fn face(folder: &str, file: &str, size: Option<i32>) -> crate::ui::ratio::RatioBox {
    let pic = img::picture(true);
    img::load_into(&pic, faces::image(folder, file));
    let r = match size {
        Some(n) => crate::ui::ratio::RatioBox::fixed(n, n, &pic),
        None => crate::ui::ratio::RatioBox::new(1.0, &pic),
    };
    r.add_css_class("object-thumb");
    r
}

fn caption(a: &Attempt) -> String {
    match (&a.guess, a.score) {
        (Some(g), Some(s)) => f("{name}, {percent}%", &[("name", g), ("percent", &((s * 100.0) as i64))]),
        (Some(g), None) => g.clone(),
        _ => t("Not recognised").to_string(),
    }
}

/// Square pictures in three columns, each a button; `text` under it when there is one.
fn grid(tiles: Vec<(gtk::Widget, Option<String>, String, Box<dyn Fn()>)>) -> gtk::Grid {
    let g = gtk::Grid::builder().column_homogeneous(true).column_spacing(10).row_spacing(10).build();
    let n = tiles.len();
    for (i, (pic, text, name, on)) in tiles.into_iter().enumerate() {
        let col = util::vbox(4);
        col.append(&pic);
        if let Some(text) = text {
            let l = util::label(&text, &["mono", "caption"]);
            l.set_lines(2);
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            col.append(&l);
        }
        let b = gtk::Button::builder().child(&col).css_classes(["flat", "face-tile"]).valign(gtk::Align::Start).build();
        b.update_property(&[gtk::accessible::Property::Label(&name)]);
        b.connect_clicked(move |_| on());
        g.attach(&b, (i % COLUMNS) as i32, (i / COLUMNS) as i32, 1, 1);
    }
    // One or two pictures are as large as three beside each other.
    for i in n..COLUMNS {
        g.attach(&util::vbox(0), i as i32, 0, 1, 1);
    }
    g
}

fn draw_overview(s: &Rc<Faces>) {
    empty(&s.over);
    error_line(s, &s.over);
    let lib = s.lib.borrow();
    s.add.set_visible(lib.is_some());
    let Some(lib) = lib.as_ref() else {
        if s.error.borrow().is_none() {
            s.over.append(&util::spinner());
        } else {
            let b = util::button(t("Retry"), &["suggested-action", "big-button"]);
            let s2 = s.clone();
            b.connect_clicked(move |_| {
                s2.error.replace(None);
                draw_overview(&s2);
                load(&s2);
            });
            s.over.append(&b);
        }
        return;
    };
    if lib.people.is_empty() && lib.attempts.is_empty() {
        s.over.append(&util::label(t("No faces yet. Frigate fills this in once face recognition has seen someone; you can also add a person here and give them pictures from “Seen lately”."), &["dim-label"]));
    }
    if !lib.people.is_empty() {
        let g = util::group(Some(t("People")));
        for p in &lib.people {
            let n = p.images.len() as i64;
            let (s2, name) = (s.clone(), p.name.clone());
            let row = util::nav_row(None, &p.name, Some(&pf(n, "{n} picture", "{n} pictures", &[("n", &n)])), move || open_person(&s2, &name));
            match p.images.first() {
                Some(file) => row.add_prefix(&face(&p.name, file, Some(48))),
                None => {
                    let tile = util::row_tile("frigate-face-symbolic");
                    tile.set_size_request(48, 48);
                    row.add_prefix(&tile);
                }
            }
            g.add(&row);
        }
        s.over.append(&g);
    }
    if !lib.attempts.is_empty() {
        let head = util::section_label(t("Seen lately"));
        head.set_margin_top(10);
        s.over.append(&head);
        s.over.append(&util::label(t("Faces Frigate tried to recognise. Tap one to say who it is: Frigate learns from it."), &["dim-label", "caption"]));
        let tiles = lib.attempts.iter().take(s.shown.get()).map(|a| {
            let text = caption(a);
            let (s2, a2) = (s.clone(), a.clone());
            let on: Box<dyn Fn()> = Box::new(move || attempt_sheet(&s2, &a2));
            (face(faces::TRAIN, &a.file, None).upcast(), Some(text.clone()), text, on)
        });
        s.over.append(&grid(tiles.collect()));
    }
}

fn open_person(s: &Rc<Faces>, name: &str) {
    let body = util::vbox(10);
    util::margins(&body, 4, 20, 24);
    let bar = util::BackBar::new(name);
    let count = bar.subtitle("");
    let delete = util::square("user-trash-symbolic", t("Delete this person"));
    let rename = util::square("document-edit-symbolic", t("Rename"));
    bar.hb.pack_end(&delete);
    bar.hb.pack_end(&rename);
    let scroll = util::scroll(&util::clamp(&body));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&bar.hb);
    tv.set_content(Some(&scroll));
    let page = adw::NavigationPage::builder().title(name).tag("face").child(&tv).build();
    let s2 = s.clone();
    crate::ui::pull::on_pull(&scroll, move || load(&s2));
    let s2 = s.clone();
    rename.connect_clicked(move |_| {
        let Some(old) = s2.person.borrow().as_ref().map(|p| p.name.clone()) else { return };
        let s3 = s2.clone();
        name_dialog(&s2, t("Rename"), &old.clone(), move |name| {
            let (s4, old, new) = (s3.clone(), old.clone(), name.clone());
            change(&s3, async move { faces::rename(&old, &name).await }, move || {
                if let Some(p) = s4.person.borrow_mut().as_mut() {
                    p.name = new;
                }
            });
        });
    });
    let s2 = s.clone();
    delete.connect_clicked(move |_| {
        let Some(name) = s2.person.borrow().as_ref().map(|p| p.name.clone()) else { return };
        let files = s2.lib.borrow().as_ref().and_then(|l| l.person(&name).map(|p| p.images.clone())).unwrap_or_default();
        let n = files.len() as i64;
        let body = pf(n, "Frigate forgets this person and deletes their {n} picture.", "Frigate forgets this person and deletes their {n} pictures.", &[("n", &n)]);
        let s3 = s2.clone();
        util::confirm(&f("Delete {name}?", &[("name", &name)]), Some(&body), t("Delete"), true, move || {
            let (name, files) = (name.clone(), files.clone());
            change(&s3, async move { faces::delete(&name, &files).await }, || {});
        });
    });
    let s2 = s.clone();
    page.connect_hidden(move |p| {
        // Gone back: this page is no longer drawn.
        let mine = s2.person.borrow().as_ref().is_some_and(|o| o.page == *p);
        let open = p.tag().is_some_and(|tag| s2.win.nav().find_page(&tag).is_some());
        if mine && !open {
            s2.person.replace(None);
        }
    });
    s.person.replace(Some(PersonPage { name: name.to_string(), page: page.clone(), bar, count, delete, body }));
    draw_person(s);
    s.win.push(&page);
}

fn draw_person(s: &Rc<Faces>) {
    let view = s.person.borrow();
    let (Some(v), lib) = (view.as_ref(), s.lib.borrow()) else { return };
    let Some(p) = lib.as_ref().and_then(|l| l.person(&v.name)) else {
        // Renamed or removed, here or elsewhere: back to the overview.
        let page = v.page.clone();
        drop(lib);
        drop(view);
        if s.win.nav().visible_page().as_ref() == Some(&page) {
            s.win.pop();
        }
        return;
    };
    empty(&v.body);
    v.bar.title.set_label(&p.name);
    v.page.set_title(&p.name);
    let n = p.images.len() as i64;
    v.count.set_label(&pf(n, "{n} picture", "{n} pictures", &[("n", &n)]));
    v.delete.set_sensitive(n > 0);
    error_line(s, &v.body);
    if p.images.is_empty() {
        v.body.append(&util::label(t("No pictures yet. Give this person pictures from “Seen lately”."), &["dim-label"]));
        return;
    }
    let tiles = p.images.iter().map(|file| {
        let (s2, name, file2) = (s.clone(), p.name.clone(), file.clone());
        let on: Box<dyn Fn()> = Box::new(move || picture_sheet(&s2, &name, &file2));
        (face(&p.name, file, None).upcast(), None, f("Picture of {name}", &[("name", &p.name)]), on)
    });
    v.body.append(&grid(tiles.collect()));
}

fn sheet(title: &str, col: &gtk::Box) -> adw::Dialog {
    let d = adw::Dialog::new();
    d.set_title(title);
    util::margins(col, 4, 20, 20);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&util::sheet_bar(&d, ""));
    let sc = util::scroll(col);
    // As high as what is in it; else only the last button showed.
    sc.set_propagate_natural_height(true);
    tv.set_content(Some(&sc));
    d.set_child(Some(&tv));
    d.set_content_width(420);
    d
}

fn delete_button(s: &Rc<Faces>, d: &adw::Dialog, folder: &str, file: &str) -> gtk::Button {
    let b = util::icon_text_button("user-trash-symbolic", t("Delete this picture"), &["destructive-action", "big-button"]);
    let (s, d, folder, file) = (s.clone(), d.clone(), folder.to_string(), file.to_string());
    b.connect_clicked(move |_| {
        d.close();
        let (folder, file) = (folder.clone(), file.clone());
        change(&s, async move { faces::delete(&folder, &[file]).await }, || {});
    });
    b
}

/// One of a person's pictures, large, with the way to delete it.
fn picture_sheet(s: &Rc<Faces>, name: &str, file: &str) {
    let col = util::vbox(14);
    let pic = face(name, file, Some(200));
    pic.set_halign(gtk::Align::Center);
    col.append(&pic);
    col.append(&util::label(&f("Frigate recognises {name} from this picture. Delete it if it shows someone else or is unclear.", &[("name", &name)]), &["dim-label"]));
    let d = sheet(name, &col);
    col.append(&delete_button(s, &d, name, file));
    util::present(&d);
}

/// A face seen lately: say who it is, or delete it.
fn attempt_sheet(s: &Rc<Faces>, a: &Attempt) {
    let col = util::vbox(12);
    let pic = face(faces::TRAIN, &a.file, Some(160));
    pic.set_halign(gtk::Align::Center);
    col.append(&pic);
    let mut text = caption(a);
    if let Some(at) = a.time {
        text = format!("{text}{}{}", t(" · "), util::fmt_time(at, "%e %b %Y, %H:%M").trim());
    }
    let l = util::label(&text, &["dim-label"]);
    l.set_xalign(0.5);
    l.set_justify(gtk::Justification::Center);
    col.append(&l);
    let d = sheet(t("Who is this?"), &col);
    d.set_content_height(680);
    let g = util::group(None);
    // First, so it is in view however many people there are.
    let (s2, d2, file) = (s.clone(), d.clone(), a.file.clone());
    g.add(&util::nav_row(Some("contact-new-symbolic"), t("Someone new"), None, move || {
        d2.close();
        let (s3, file) = (s2.clone(), file.clone());
        name_dialog(&s2, t("Add a person"), "", move |name| {
            let file = file.clone();
            change(
                &s3,
                async move {
                    faces::create(&name).await?;
                    faces::classify(&file, &name).await
                },
                || {},
            );
        });
    }));
    for p in s.lib.borrow().iter().flat_map(|l| &l.people) {
        let (s2, d2, file, name) = (s.clone(), d.clone(), a.file.clone(), p.name.clone());
        let row = util::nav_row(None, &p.name, None, move || {
            d2.close();
            let (file, name) = (file.clone(), name.clone());
            change(&s2, async move { faces::classify(&file, &name).await }, || {});
        });
        if let Some(file) = p.images.first() {
            row.add_prefix(&face(&p.name, file, Some(36)));
        } else {
            row.add_prefix(&util::row_tile("frigate-face-symbolic"));
        }
        g.add(&row);
    }
    col.append(&g);
    col.append(&delete_button(s, &d, faces::TRAIN, &a.file));
    util::present(&d);
}

/// Asks for a name; Save works once it is one the server can use and nobody has it yet.
fn name_dialog(s: &Rc<Faces>, title: &str, initial: &str, then: impl Fn(String) + 'static) {
    let taken: Vec<String> = s.lib.borrow().iter().flat_map(|l| l.people.iter().map(|p| p.name.to_lowercase())).collect();
    let d = adw::AlertDialog::new(Some(title), None);
    let e = gtk::Entry::builder().text(initial).max_length(64).activates_default(true).build();
    let col = util::vbox(6);
    col.append(&util::labelled(t("Name"), &e));
    let problem = util::label("", &["error", "caption"]);
    problem.set_visible(false);
    col.append(&problem);
    d.set_extra_child(Some(&col));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Save"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    d.set_response_enabled("ok", false);
    let (weak, initial) = (d.downgrade(), initial.to_string());
    e.connect_changed(move |e| {
        let name = e.text().trim().to_string();
        let exists = taken.contains(&name.to_lowercase()) && name.to_lowercase() != initial.to_lowercase();
        let usable = faces::name_ok(&name);
        problem.set_label(if exists { t("There is already someone with that name.") } else { t("A name can't contain a slash, #, ? or a percent sign.") });
        problem.set_visible(!name.is_empty() && (exists || !usable));
        if let Some(d) = weak.upgrade() {
            d.set_response_enabled("ok", usable && !exists && name != initial);
        }
    });
    let e2 = e.clone();
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            then(e2.text().trim().to_string());
        }
    });
    util::present(&d);
    e.grab_focus();
    e.set_position(-1);
}
