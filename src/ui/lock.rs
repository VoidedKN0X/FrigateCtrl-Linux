// SPDX-License-Identifier: GPL-3.0-only
//! The lock screen and the PIN screens (AppLock.kt, LockKit.kt): a PIN pad, fingerprint unlock
//! through fprintd, "Forgot PIN?", and when to lock again after leaving the app.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

pub use crate::data::away::expect_return;
use crate::data::fprint::{self, Answer};
use crate::data::{away, lock, prefs, session};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::cover::{self, own};
use crate::ui::util;
use crate::ui::window::Window;

thread_local! {
    static LOCKED: Cell<bool> = Cell::new(lock::enabled());
}

pub fn is_locked() -> bool {
    LOCKED.with(|l| l.get())
}

/// Logged out: nothing is locked any more.
pub fn clear_locked() {
    LOCKED.with(|l| l.set(false));
}

/// "Lock again" in milliseconds; None: only when the app restarts.
fn timeout_ms() -> Option<i64> {
    let after = prefs::load().lock_after() as i64;
    (after >= 0).then_some(after * 1000)
}

/// The app lock is on and the lock-again time has passed while away.
pub fn expired() -> bool {
    lock::enabled() && away::must_lock(timeout_ms())
}

pub fn left_app() {
    away::left();
    // "As soon as you leave" locks without waiting for the return, so the key is gone in the background.
    away::when_gone(|| {
        if timeout_ms() == Some(0) && expired() {
            if let Some(w) = Window::current() {
                lock_now(&w);
            }
        }
    });
}

pub fn returned(win: &Window) {
    let exp = expired();
    away::here();
    if !is_locked() && exp {
        lock_now(win);
    }
}

/// Locks: the vault key is wiped, a sealed sign-in becomes unreadable, the lock screen shows.
pub fn lock_now(win: &Window) {
    if !lock::enabled() || is_locked() {
        return;
    }
    LOCKED.with(|l| l.set(true));
    lock::close();
    if session::sealed() {
        crate::api::api().lock_down();
    }
    crate::ui::img::clear();
    show(win);
}

/// The window is about to come back on the screen: the lock covers it first.
pub fn before_showing(win: &Window) {
    if !is_locked() && expired() {
        lock_now(win);
    }
}

thread_local! {
    /// The page that waits for the keyring shows; the number tells one from the next.
    static WAITING: Cell<u32> = const { Cell::new(0) };
    static LAST: Cell<u32> = const { Cell::new(0) };
}

/// It can't be read whether there is a lock, and only the keyring knows: nothing of the app until it says so.
fn waiting(win: &Window) {
    let page = adw::StatusPage::builder()
        .icon_name("system-lock-screen-symbolic")
        .title(t("Waiting for the keyring"))
        .description(t("It isn't clear whether the app lock is on, because its file couldn't be read. This phone's keyring knows, and FrigateCtrl goes on by itself as soon as it answers."))
        .css_classes(["lock-bg"])
        .build();
    let again = gtk::Button::builder().label(t("Try again")).css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).build();
    page.set_child(Some(&again));
    let nr = LAST.with(|l| l.replace(l.get() + 1)) + 1;
    WAITING.with(|w| w.set(nr));
    again.connect_clicked(move |b| {
        b.set_sensitive(false);
        let b = b.clone();
        rt::spawn_local(async move {
            crate::data::guard::ask_again();
            ask_keyring(nr).await;
            b.set_sensitive(true);
        });
    });
    cover::show(win.widget(), &page);
    rt::spawn_local(async move {
        let mut wait = 3;
        while WAITING.with(|w| w.get()) == nr {
            glib::timeout_future_seconds(wait).await;
            wait = (wait * 2).min(15);
            ask_keyring(nr).await;
        }
    });
}

/// Asks the keyring about the lock, while page [nr] still waits.
async fn ask_keyring(nr: u32) {
    if WAITING.with(|w| w.get()) == nr {
        settled(rt::run(lock::reconcile()).await);
    }
}

/// The keyring was asked about the lock; [turned_on]: it is on because of what the keyring said.
pub fn settled(turned_on: bool) {
    let Some(win) = Window::current() else {
        LOCKED.with(|l| l.set(lock::enabled()));
        return;
    };
    if !lock::asking() && WAITING.with(|w| w.replace(0)) != 0 {
        if lock::enabled() {
            show(&win);
        } else {
            unlocked(&win);
        }
    } else if turned_on {
        if is_locked() {
            show(&win);
        } else {
            lock_now(&win);
        }
    }
    // (The lock's file may have turned out to be damaged only now, and what was found before waited.)
    crate::ui::window::tell_unreadable(win.widget());
}

/// Shows the lock screen over everything (cover.rs).
pub fn show(win: &Window) {
    LOCKED.with(|l| l.set(true));
    if lock::asking() {
        waiting(win);
    } else {
        cover::show(win.widget(), &lock_screen(win));
    }
}

fn hide_layer(win: &Window) {
    cover::hide(win.widget());
}

/// The vault is open (PIN or fingerprint): read a sealed sign-in again and show the app.
fn unlocked(win: &Window) {
    LOCKED.with(|l| l.set(false));
    hide_layer(win);
    if lock::take_unsaved() {
        util::toast(t("Unlocked, but this couldn't be saved. Is this phone's storage full?"));
    }
    crate::saved::later();
    crate::ui::window::tell_unreadable(win.widget());
    // A certificate that changed while locked: ask now.
    win.watch();
    let w = win.clone();
    rt::spawn_local(async move {
        let sealed = session::sealed();
        rt::run(async move {
            // Sealed now if it should be (the app stopped between turning the lock on and sealing).
            session::reseal().await;
            if sealed || session::silent() {
                session::load().await;
            }
        })
        .await;
        if w.is_ready() {
            w.take_pending();
            if sealed && prefs::load().notify_enabled {
                crate::notify::check_now(None);
            }
        } else {
            w.after_unlock();
        }
    });
}

/// A hardware keyboard goes on typing here when nothing has the focus any more: a button that can't be pressed for a while
/// loses it, and what opens under the lock takes it away.
fn keep_keys(root: &gtk::Box) {
    let watched: Rc<Cell<Option<(gtk::Window, glib::SignalHandlerId)>>> = Rc::default();
    let w2 = watched.clone();
    root.connect_map(move |root| {
        let Some(win) = root.root().and_downcast::<gtk::Window>() else { return };
        let root = root.downgrade();
        let id = win.connect_focus_widget_notify(move |_| {
            let root = root.clone();
            glib::idle_add_local_once(move || {
                if let Some(root) = root.upgrade().filter(|r| r.is_mapped() && r.root().is_some_and(|w| w.focus().is_none())) {
                    root.grab_focus();
                }
            });
        });
        w2.set(Some((win, id)));
    });
    root.connect_unmap(move |_| {
        if let Some((win, id)) = watched.take() {
            win.disconnect(id);
        }
    });
}

struct Pad {
    root: gtk::Box,
    message: gtk::Label,
    room: gtk::Stack,
    dots: gtk::Box,
    confirm: gtk::Button,
    finger: gtk::Button,
    bottom: gtk::Box,
    pin: RefCell<String>,
    busy: Cell<bool>,
    /// A PIN is being checked and the keyring takes its time: the message says so, whatever the fingerprint reader reports.
    waits: Cell<bool>,
    min_dots: Cell<usize>,
    on_digit: RefCell<Option<Rc<dyn Fn(&str)>>>,
    on_confirm: RefCell<Option<Rc<dyn Fn(&str)>>>,
}

impl Pad {
    fn new(title: &str) -> Rc<Pad> {
        let root = util::vbox(14);
        root.add_css_class("lock-screen");
        root.set_valign(gtk::Align::Center);
        root.set_halign(gtk::Align::Center);
        root.set_margin_top(24);
        root.set_margin_start(20);
        root.set_margin_end(20);
        root.set_margin_bottom(24);
        let brand = gtk::Label::new(Some("VKNXWORKS · CTRL"));
        brand.add_css_class("lock-brand");
        root.append(&brand);
        let icon = gtk::Image::from_icon_name("system-lock-screen-symbolic");
        icon.set_pixel_size(40);
        icon.add_css_class("accent");
        root.append(&icon);
        let title_l = gtk::Label::new(Some(title));
        title_l.add_css_class("title-1");
        title_l.set_wrap(true);
        title_l.set_justify(gtk::Justification::Center);
        root.append(&title_l);
        let message = gtk::Label::new(None);
        message.set_wrap(true);
        message.set_justify(gtk::Justification::Center);
        message.set_max_width_chars(34);
        message.add_css_class("dim-label");
        message.set_valign(gtk::Align::Start);
        let room = gtk::Stack::new();
        room.add_child(&message);
        room.set_visible_child(&message);
        root.append(&room);
        let dots = util::hbox(10);
        dots.set_halign(gtk::Align::Center);
        dots.set_margin_top(6);
        dots.set_margin_bottom(6);
        root.append(&dots);
        let grid = gtk::Grid::new();
        grid.set_row_spacing(12);
        grid.set_column_spacing(18);
        grid.set_halign(gtk::Align::Center);
        let finger = gtk::Button::from_icon_name("frigate-fingerprint-symbolic");
        finger.set_tooltip_text(Some(t("Use fingerprint")));
        finger.add_css_class("pin-key");
        finger.add_css_class("flat");
        finger.set_visible(false);
        let back = gtk::Button::from_icon_name("edit-clear-symbolic");
        back.set_tooltip_text(Some(t("Delete")));
        back.add_css_class("pin-key");
        back.add_css_class("flat");
        let confirm = util::button(t("Next"), &["suggested-action", "pill"]);
        confirm.set_halign(gtk::Align::Center);
        confirm.set_sensitive(false);
        confirm.set_opacity(0.0);
        confirm.update_state(&[gtk::accessible::State::Hidden(true)]);
        let bottom = util::vbox(4);
        bottom.set_halign(gtk::Align::Center);
        let pad = Rc::new(Pad { root: root.clone(), message, room, dots, confirm: confirm.clone(), finger: finger.clone(), bottom: bottom.clone(), pin: RefCell::new(String::new()), busy: Cell::new(false), waits: Cell::new(false), min_dots: Cell::new(lock::PIN_MIN), on_digit: RefCell::new(None), on_confirm: RefCell::new(None) });
        for d in 0..10 {
            let b = gtk::Button::with_label(&d.to_string());
            b.add_css_class("pin-key");
            let (col, row) = if d == 0 { (1, 3) } else { ((d - 1) % 3, (d - 1) / 3) };
            grid.attach(&b, col, row, 1, 1);
            let p = Rc::downgrade(&pad);
            b.connect_clicked(move |_| {
                if let Some(p) = p.upgrade() {
                    p.digit(&d.to_string());
                }
            });
        }
        grid.attach(&finger, 0, 3, 1, 1);
        grid.attach(&back, 2, 3, 1, 1);
        let p = Rc::downgrade(&pad);
        back.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                p.back();
            }
        });
        root.append(&grid);
        root.append(&confirm);
        let p = Rc::downgrade(&pad);
        confirm.connect_clicked(move |_| {
            if let Some(p) = p.upgrade() {
                let pin = p.pin.borrow().clone();
                if let Some(c) = { let v = p.on_confirm.borrow().clone(); v } {
                    c(&pin);
                }
            }
        });
        root.append(&bottom);
        // Typing on a keyboard works too.
        let keys = gtk::EventControllerKey::new();
        // (Before the button that has the focus: Enter typed that digit instead of giving the PIN.)
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let p = Rc::downgrade(&pad);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(p) = p.upgrade() else { return glib::Propagation::Proceed };
            if let Some(c) = key.to_unicode().filter(|c| c.is_ascii_digit()) {
                if p.bottom.focus_child().is_some() {
                    p.root.grab_focus(); // ("Forgot PIN?" had the focus: Enter opened its question again)
                }
                p.digit(&c.to_string());
                return glib::Propagation::Stop;
            }
            match key {
                gtk::gdk::Key::BackSpace => {
                    p.back();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    if p.finger.has_focus() || p.bottom.focus_child().is_some() {
                        return glib::Propagation::Proceed;
                    }
                    let pin = p.pin.borrow().clone();
                    if p.confirm.is_sensitive() {
                        if let Some(c) = { let v = p.on_confirm.borrow().clone(); v } {
                            c(&pin);
                        }
                    }
                    glib::Propagation::Stop
                }
                k => {
                    use gtk::gdk::Key;
                    if matches!(k, Key::Tab | Key::ISO_Left_Tab | Key::Up | Key::Down | Key::Left | Key::Right) {
                        if let Some(v) = p.root.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>() {
                            v.set_scroll_to_focus(true);
                        }
                    }
                    glib::Propagation::Proceed
                }
            }
        });
        root.add_controller(keys);
        root.set_focusable(true);
        keep_keys(&root);
        pad.redraw();
        pad
    }

    fn digit(&self, d: &str) {
        if self.busy.get() || self.pin.borrow().len() >= lock::PIN_MAX {
            return;
        }
        self.pin.borrow_mut().push_str(d);
        crate::haptic::haptic(crate::app_id(), crate::haptic::TOUCH);
        self.redraw();
        if let Some(f) = { let v = self.on_digit.borrow().clone(); v } {
            let pin = self.pin.borrow().clone();
            f(&pin);
        }
    }

    fn back(&self) {
        if self.busy.get() {
            return; // (as the digits: a PIN is being checked, or too many tries)
        }
        self.pin.borrow_mut().pop();
        if self.pin.borrow().len() < lock::PIN_MIN {
            self.show_confirm(false);
        }
        self.redraw();
    }

    /// The button below the digits; its room stays while it is hidden, so the keys stay where they are.
    fn show_confirm(&self, on: bool) {
        self.confirm.set_sensitive(on);
        self.confirm.set_opacity(if on { 1.0 } else { 0.0 });
        self.confirm.update_state(&[gtk::accessible::State::Hidden(!on)]);
    }

    fn clear(&self) {
        self.pin.borrow_mut().clear();
        self.show_confirm(false);
        self.redraw();
    }

    fn redraw(&self) {
        while let Some(c) = self.dots.first_child() {
            self.dots.remove(&c);
        }
        let n = self.pin.borrow().len();
        for i in 0..n.max(self.min_dots.get()) {
            let d = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            d.add_css_class("pin-dot");
            if i < n {
                d.add_css_class("filled");
            }
            self.dots.append(&d);
        }
    }

    /// Keeps the room of the longest of [texts] above the digits, so the keys stay where they are when the text goes
    /// or changes. (Only the page of a stack that shows is seen or read aloud; its size is that of the largest.)
    fn keep_room(&self, texts: &[&str]) {
        for x in texts {
            let l = gtk::Label::builder().label(*x).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).max_width_chars(34).accessible_role(gtk::AccessibleRole::Presentation).build();
            l.update_state(&[gtk::accessible::State::Hidden(true)]);
            self.room.add_child(&l);
        }
    }
    /// Back to where the text is: on its side the page is longer than the window, and who had scrolled down to the last digits
    /// saw neither the dots nor "Wrong PIN". (Once after a try and at a new step, never from the countdown: the page would go
    /// up every second.)
    fn to_top(&self) {
        if let Some(v) = self.root.ancestor(gtk::Viewport::static_type()).and_downcast::<gtk::Viewport>() {
            v.set_scroll_to_focus(false);
            if let Some(a) = v.vadjustment() {
                a.set_value(0.0);
            }
        }
    }
    fn say(&self, text: &str, error: bool) {
        if self.waits.get() {
            return;
        }
        self.message.set_text(text);
        if error {
            self.message.add_css_class("error");
            self.message.remove_css_class("dim-label");
        } else {
            self.message.remove_css_class("error");
            self.message.add_css_class("dim-label");
        }
    }

    fn wrapper(&self) -> gtk::Widget {
        let s = util::scroll(&self.root);
        s.add_css_class("lock-bg");
        // With the phone on its side it began at its end: it had followed the focus, which is on the whole page. The dots
        // and "Wrong PIN" were out of sight. (The first Tab or arrow key makes it follow again: "Forgot PIN?" is at the end.)
        if let Some(v) = s.child().and_downcast::<gtk::Viewport>() {
            v.set_scroll_to_focus(false);
        }
        s.upcast()
    }
}

fn lockout_text(secs: f64) -> String {
    f("Too many tries. Try again in {a0} s", &[("a0", &(secs.ceil() as i64) as &dyn std::fmt::Display)])
}

/// Counts a wrong-PIN wait down on the pad.
fn tick_lockout(pad: &Rc<Pad>, normal: Rc<dyn Fn() -> String>) {
    let left = lock::lockout_remaining();
    if left <= 0.0 {
        return;
    }
    pad.say(&lockout_text(left), true);
    pad.busy.set(true);
    let p = Rc::downgrade(pad);
    glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
        let Some(p) = p.upgrade() else { return glib::ControlFlow::Break };
        let left = lock::lockout_remaining();
        if left <= 0.0 {
            p.busy.set(false);
            p.say(&normal(), false);
            return glib::ControlFlow::Break;
        }
        p.say(&lockout_text(left), true);
        glib::ControlFlow::Continue
    });
}

fn lock_screen(win: &Window) -> gtk::Widget {
    let pad = Pad::new(t("Locked"));
    let saved = lock::pin_length();
    pad.min_dots.set(lock::PIN_MIN.max(saved));
    let pin_due = lock::bio_enabled() && lock::pin_required();
    let normal: Rc<dyn Fn() -> String> = Rc::new(move || if pin_due { t("Enter your PIN. It's needed after a restart and every 72 hours.").to_string() } else { t("Enter your PIN").to_string() });
    // (Not of the one for a key that is gone: no PIN helps then.)
    pad.keep_room(&[&lockout_text(99999.0), t("Can't read the keyring. Unlock it and try again.")]);
    if lock::bio_enabled() {
        pad.keep_room(&[t("Couldn't unlock with your fingerprint. Use your PIN."), t("Enter your PIN. It's needed after a restart and every 72 hours.")]);
    }
    pad.say(&normal(), false);
    let submit: Rc<dyn Fn(&str)> = {
        let (p, w, normal) = (Rc::downgrade(&pad), win.clone(), normal.clone());
        Rc::new(move |pin: &str| {
            let Some(pad) = p.upgrade() else { return };
            if pad.busy.get() || pin.len() < lock::PIN_MIN {
                return;
            }
            pad.busy.set(true);
            let pin = pin.to_string();
            let (w, normal) = (w.clone(), normal.clone());
            rt::spawn_local(async move {
                let mut check = Box::pin(rt::run(async move { lock::unlock_with_pin(&pin).await }));
                let r = match glib::future_with_timeout(std::time::Duration::from_secs(3), &mut check).await {
                    Ok(r) => r,
                    // Its password question may be up for two minutes: the page says what it waits for.
                    Err(_) => {
                        pad.say(t("Waiting for the keyring"), false);
                        pad.waits.set(true);
                        let r = check.await;
                        pad.waits.set(false);
                        r
                    }
                };
                pad.busy.set(false);
                match r {
                    lock::PinResult::Ok if !is_locked() => {} // The finger was first.
                    lock::PinResult::Ok => {
                        unlocked(&w);
                        if lock::bio_enabled() && lock::known_fingers().is_empty() {
                            if let Some(f) = fprint::fingers().await {
                                lock::note_fingers(&f);
                            }
                        }
                    }
                    lock::PinResult::Unavailable => {
                        pad.clear();
                        pad.say(t("Can't read the keyring. Unlock it and try again."), true);
                        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                        pad.to_top();
                    }
                    lock::PinResult::KeyGone => {
                        pad.clear();
                        pad.say(t("What this phone kept to check your PIN with is gone, so no PIN can be checked. Your PIN isn't wrong. \"Forgot PIN?\" starts over."), true);
                        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                        pad.to_top();
                    }
                    _ => {
                        pad.clear();
                        pad.say(t("Wrong PIN"), true);
                        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                        pad.to_top();
                        tick_lockout(&pad, normal);
                    }
                }
            });
        })
    };
    {
        let submit = submit.clone();
        let p = Rc::downgrade(&pad);
        pad.on_digit.replace(Some(Rc::new(move |pin: &str| {
            if let Some(pad) = p.upgrade() {
                pad.show_confirm(pin.len() >= lock::PIN_MIN && pin.len() != saved);
                if pin.len() == saved {
                    submit(pin);
                }
            }
        })));
    }
    pad.on_confirm.replace(Some(submit));
    pad.confirm.set_label(t("Done"));
    // Fingerprint unlock, asked on every lock and every return, while this page shows in the window in front.
    let can_bio = lock::bio_enabled() && !pin_due && !lock::known_fingers().is_empty();
    pad.finger.set_visible(can_bio);
    if can_bio {
        let (p, p2, w, normal) = (Rc::downgrade(&pad), Rc::downgrade(&pad), win.clone(), normal.clone());
        let ask = fprint::offer(&pad.root, fprint::Page {
            fingers: Box::new(|| Some(lock::known_fingers()).filter(|_| lock::bio_enabled() && !lock::pin_required() && lock::lockout_remaining() == 0.0)),
            asking: Box::new(move |on| {
                let Some(pad) = p.upgrade() else { return };
                if on {
                    pad.say(t("Use fingerprint"), false);
                } else if pad.message.text() == t("Use fingerprint") {
                    pad.say(&normal(), false);
                }
            }),
            answer: Box::new(move |a| {
                let (p, w) = (p2.clone(), w.clone());
                rt::spawn_local(async move {
                    if a == Answer::Busy {
                        return;
                    }
                    let ok = a == Answer::Match && is_locked() && rt::run(lock::unlock_with_bio()).await;
                    if a == Answer::Changed {
                        rt::run(lock::disable_bio()).await;
                    }
                    let Some(pad) = p.upgrade() else { return };
                    if !is_locked() || !pad.root.is_mapped() {
                        return; // The PIN was first.
                    }
                    if ok {
                        unlocked(&w);
                    } else if !lock::bio_enabled() {
                        pad.finger.set_visible(false);
                        pad.say(t("A fingerprint was added or removed. Unlock with your PIN, then turn fingerprint unlock on again."), true);
                    } else {
                        pad.say(t("Couldn't unlock with your fingerprint. Use your PIN."), true);
                    }
                });
            }),
        });
        pad.finger.connect_clicked(move |_| ask());
    }
    let forgot = util::button(t("Forgot PIN?"), &["flat", "dim-label"]);
    let w = win.clone();
    let p = Rc::downgrade(&pad);
    forgot.connect_clicked(move |_| {
        let (w, p) = (w.clone(), p.clone());
        own(|| util::confirm(t("Forgot your PIN?"), Some(t("The PIN can't be recovered, because your login is encrypted with it. FrigateCtrl will log out and forget the server, the app lock and anything kept from the server. Your Frigate server isn't changed. If your phone has a screen lock, you'll confirm with it first.")), t("Log out and reset"), true, move || {
            let (w, p) = (w.clone(), p.clone());
            rt::spawn_local(async move {
                let Some(pad) = p.upgrade() else { return };
                if owner_agrees(&w, &pad).await && keyring_opens(&w, &pad).await {
                    reset(&w, p);
                }
            });
        }));
    });
    pad.bottom.append(&forgot);
    tick_lockout(&pad, normal);
    let wrapper = pad.wrapper();
    let r = pad.root.clone();
    glib::idle_add_local_once(move || {
        r.grab_focus();
    });
    // The pad lives as long as its widget.
    unsafe { wrapper.set_data("pad", pad) };
    wrapper
}

/// "Forgot PIN?" erases only for the phone's owner: asks for the phone's own password (its polkit prompt). False: nothing
/// may be erased. It was refused or closed, or the app was unlocked meanwhile.
async fn owner_agrees(win: &Window, pad: &Pad) -> bool {
    pad.busy.set(true);
    pad.clear();
    pad.say(t("Confirm with your phone's password"), false);
    let at = lock::locks();
    let yes = lock::confirm_owner().await != Some(false);
    pad.busy.set(lock::lockout_remaining() > 0.0);
    // (A finger or the PIN may have opened it while the prompt was there; locked again, it asks anew.)
    if !cover::shown(win.widget()) || lock::locks() != at || !pad.root.is_mapped() {
        return false;
    }
    if !yes {
        pad.say(t("Couldn't confirm it's you. Nothing was deleted."), true);
        pad.to_top();
    }
    yes
}

/// The lock can only go when the keyring is open, and its password question can take two minutes: asked before anything is
/// deleted. False: it stayed shut, or the app was unlocked meanwhile; nothing may be erased.
async fn keyring_opens(win: &Window, pad: &Pad) -> bool {
    pad.busy.set(true);
    pad.say(t("Waiting for the keyring"), false);
    pad.waits.set(true);
    pad.bottom.set_sensitive(false);
    let at = lock::locks();
    let open = rt::run(lock::keyring_opens()).await;
    pad.waits.set(false);
    pad.bottom.set_sensitive(true);
    pad.busy.set(lock::lockout_remaining() > 0.0);
    if !cover::shown(win.widget()) || lock::locks() != at || !pad.root.is_mapped() {
        return false;
    }
    if !open {
        pad.say(t("This phone's keyring didn't answer, so nothing was changed. Try again."), true);
        pad.to_top();
    }
    open
}

/// "Forgot PIN?" confirmed: written down first, then FrigateCtrl logs out, then the lock goes off.
/// Cut off halfway, it is finished at the next start.
fn reset(win: &Window, pad: std::rc::Weak<Pad>) {
    let w = win.clone();
    rt::spawn_local(async move {
        if crate::data::reset::begin() {
            crate::ui::window::forget_server_data();
        }
        if !rt::run(crate::data::reset::run()).await {
            if let Some(p) = pad.upgrade() {
                p.say(t("Couldn't delete everything, so the app lock stays on. Try again."), true);
            }
            return;
        }
        LOCKED.with(|l| l.set(false));
        hide_layer(&w);
        if let Some(d) = w.widget().visible_dialog() {
            d.force_close();
        }
        w.log_out();
    });
}

/// Turning the lock on, changing the PIN, or turning it off (from Settings).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PinRequest {
    Enable,
    Change,
    Disable,
    /// Before a finger can open the app: only who knows the PIN decides that.
    Fingerprint,
}

/// True while the page that shows now stays in front: a question to the reader belongs to that page, and ends with it.
pub fn page_stays(win: &Window) -> impl Fn() -> bool + 'static {
    let nav = win.nav().clone();
    let page = nav.visible_page();
    move || nav.visible_page() == page
}

pub fn request(win: &Window, req: PinRequest, done: impl Fn(bool) + 'static) {
    if (req == PinRequest::Enable) == lock::enabled() && req != PinRequest::Change {
        return done(false);
    }
    let (title, intro) = match req {
        PinRequest::Enable => (t("Choose an app PIN"), f("At least {a0} digits, different from your phone's PIN. If you forget it, the only way back in is to log out and log in again.", &[("a0", &lock::PIN_MIN as &dyn std::fmt::Display)])),
        PinRequest::Change => (t("Change app PIN"), f("At least {a0} digits, different from your phone's PIN.", &[("a0", &lock::PIN_MIN as &dyn std::fmt::Display)])),
        PinRequest::Disable => (t("Turn off app lock"), t("Enter your app PIN to turn the lock off.").to_string()),
        PinRequest::Fingerprint => (t("Unlock with fingerprint"), String::new()),
    };
    let pad = Pad::new(title);
    // 0: current PIN, 1: new PIN, 2: new PIN again.
    let step = Rc::new(Cell::new(if req == PinRequest::Enable { 1 } else { 0 }));
    let first = Rc::new(RefCell::new(String::new()));
    let done = Rc::new(done);
    let intro = Rc::new(intro);
    let prompt: Rc<dyn Fn(&Pad)> = {
        let (step, intro) = (step.clone(), intro.clone());
        Rc::new(move |pad: &Pad| {
            let s = step.get();
            pad.say(if s == 0 { t("Enter your current PIN") } else if s == 1 { intro.as_str() } else { t("Enter the same PIN again") }, false);
            pad.confirm.set_label(if s == 2 || (s == 0 && req != PinRequest::Change) { t("Done") } else { t("Next") });
        })
    };
    pad.keep_room(&[intro.as_str(), t("Too easy to guess. Try a less obvious PIN."), t("The PINs didn't match. Start again."), t("Couldn't save the PIN. Try again.")]);
    if step.get() == 0 {
        pad.keep_room(&[&lockout_text(99999.0), t("Can't read the keyring. Unlock it and try again."), t("This phone's keyring didn't answer, so nothing was changed. Try again.")]);
    }
    prompt(&pad);
    {
        let p = Rc::downgrade(&pad);
        pad.on_digit.replace(Some(Rc::new(move |pin: &str| {
            if let Some(pad) = p.upgrade() {
                pad.show_confirm(pin.len() >= lock::PIN_MIN);
            }
        })));
    }
    let at = lock::locks();
    // Cancelled while the PIN was checked: nothing is turned on or off any more. Once it is being saved, Cancel waits.
    let (left, saving) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let finish: Rc<dyn Fn(String)> = {
        let (w, p, done, saving) = (win.clone(), Rc::downgrade(&pad), done.clone(), saving.clone());
        Rc::new(move |pin: String| {
            let Some(pad) = p.upgrade() else { return };
            if req == PinRequest::Fingerprint {
                // The app locked meanwhile: the lock stays, and nothing is turned on.
                let still = !is_locked() && lock::locks() == at;
                if still {
                    hide_layer(&w);
                }
                return done(still);
            }
            pad.busy.set(true);
            saving.set(true);
            let (w, done, saving) = (w.clone(), done.clone(), saving.clone());
            rt::spawn_local(async move {
                let ok = rt::run(async move {
                    match req {
                        PinRequest::Enable => {
                            if !lock::set_up(&pin).await {
                                return false;
                            }
                            session::reseal().await;
                            true
                        }
                        PinRequest::Change => lock::change_pin(&pin).await,
                        PinRequest::Disable => {
                            // The login goes back to keyring-only protection.
                            session::disable_lock(at).await
                        }
                        PinRequest::Fingerprint => true,
                    }
                })
                .await;
                pad.busy.set(false);
                saving.set(false);
                if !ok && req == PinRequest::Disable && lock::locks() != at {
                    // Locked meanwhile: the lock stays, and its page took this one's place.
                    return done(false);
                }
                if !ok {
                    pad.clear();
                    pad.say(if req == PinRequest::Disable { t("This phone's keyring didn't answer, so nothing was changed. Try again.") } else { t("Couldn't save the PIN. Try again.") }, true);
                    pad.to_top();
                    return;
                }
                // The app locked while the PIN was being changed: the lock stays.
                if req != PinRequest::Change {
                    LOCKED.with(|l| l.set(false));
                }
                if !is_locked() {
                    hide_layer(&w);
                }
                done(true);
            });
        })
    };
    let next: Rc<dyn Fn(&str)> = {
        let (p, step, first, prompt, left, done) = (Rc::downgrade(&pad), step.clone(), first.clone(), prompt.clone(), left.clone(), done.clone());
        Rc::new(move |pin: &str| {
            let Some(pad) = p.upgrade() else { return };
            if pad.busy.get() || pin.len() < lock::PIN_MIN {
                return;
            }
            match step.get() {
                0 => {
                    pad.busy.set(true);
                    let entered = pin.to_string();
                    let (p2, step, prompt, finish, left, done) = (pad.clone(), step.clone(), prompt.clone(), finish.clone(), left.clone(), done.clone());
                    rt::spawn_local(async move {
                        let e = entered.clone();
                        let r = rt::run(async move { lock::confirm_with_pin(&e, at).await }).await;
                        p2.busy.set(false);
                        p2.clear();
                        if left.get() {
                            return;
                        }
                        if r == lock::PinResult::Locked {
                            // The lock's page took this one's place.
                            return done(false);
                        }
                        // Test hook: CTRL_TEST_LOCK_AFTER_PIN=1 locks in the turn of the main loop that comes after this check.
                        #[cfg(feature = "testhooks")]
                        if std::env::var("CTRL_TEST_LOCK_AFTER_PIN").is_ok() {
                            glib::idle_add_local_full(glib::Priority::HIGH, move || {
                                println!("TEST locks after the check");
                                if let Some(w) = Window::current() {
                                    lock_now(&w);
                                }
                                glib::ControlFlow::Break
                            });
                        }
                        if r == lock::PinResult::Ok {
                            if req != PinRequest::Change {
                                finish(entered);
                            } else {
                                step.set(1);
                                prompt(&p2);
                                p2.to_top();
                            }
                        } else if r == lock::PinResult::Unavailable {
                            p2.say(t("Can't read the keyring. Unlock it and try again."), true);
                            crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                            p2.to_top();
                        } else if r == lock::PinResult::KeyGone {
                            p2.say(t("What this phone kept to check your PIN with is gone, so no PIN can be checked. Your PIN isn't wrong. \"Forgot PIN?\" starts over."), true);
                            crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                            p2.to_top();
                        } else {
                            p2.say(t("Wrong PIN"), true);
                            crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                            p2.to_top();
                            let pr = prompt.clone();
                            let p3 = p2.clone();
                            tick_lockout(&p2, Rc::new(move || {
                                pr(&p3);
                                p3.message.text().to_string()
                            }));
                        }
                    });
                }
                1 => {
                    if lock::is_obvious(pin) || !lock::valid_pin(pin) {
                        pad.clear();
                        pad.say(t("Too easy to guess. Try a less obvious PIN."), true);
                        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                        pad.to_top();
                        return;
                    }
                    first.replace(pin.to_string());
                    step.set(2);
                    pad.clear();
                    prompt(&pad);
                    pad.to_top();
                }
                _ => {
                    if *first.borrow() != pin {
                        first.replace(String::new());
                        step.set(1);
                        pad.clear();
                        pad.say(t("The PINs didn't match. Start again."), true);
                        crate::haptic::haptic(crate::app_id(), crate::haptic::FIRM);
                        pad.to_top();
                        return;
                    }
                    let pin = pin.to_string();
                    pad.clear();
                    finish(pin);
                }
            }
        })
    };
    pad.on_confirm.replace(Some(next));
    let cancel = util::button(t("Cancel"), &["flat"]);
    let (w, d) = (win.clone(), done.clone());
    cancel.connect_clicked(move |_| {
        if saving.get() {
            return;
        }
        left.set(true);
        hide_layer(&w);
        d(false);
    });
    pad.bottom.append(&cancel);
    if req != PinRequest::Enable {
        let normal: Rc<dyn Fn() -> String> = Rc::new(|| t("Enter your current PIN").to_string());
        tick_lockout(&pad, normal);
    }
    let wrapper = pad.wrapper();
    let r = pad.root.clone();
    glib::idle_add_local_once(move || {
        r.grab_focus();
    });
    unsafe { wrapper.set_data("pad", pad) };
    // In the place of the lock: the app is hidden behind it, and a lock that comes takes it over.
    cover::show(win.widget(), &wrapper);
}
