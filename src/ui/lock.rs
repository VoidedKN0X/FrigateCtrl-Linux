// SPDX-License-Identifier: GPL-3.0-only
//! The lock screen and the PIN screens (AppLock.kt, LockKit.kt): a PIN pad, fingerprint unlock
//! through fprintd, "Forgot PIN?", and when to lock again after leaving the app.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::data::{lock, prefs, session};
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::util;
use crate::ui::window::Window;

thread_local! {
    static LOCKED: Cell<bool> = Cell::new(lock::enabled());
    /// When FrigateCtrl was last sent to the background (boot-clock seconds), 0 while on screen.
    static LEFT_AT: Cell<f64> = const { Cell::new(0.0) };
    /// The current trip away was started by the app itself (a link, a trailer, a file dialog).
    static EXEMPT: Cell<bool> = const { Cell::new(false) };
    static EXPECT_RETURN: Cell<f64> = const { Cell::new(0.0) };
}

fn now() -> f64 {
    std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next().and_then(|x| x.parse().ok())).unwrap_or_else(|| glib::monotonic_time() as f64 / 1e6)
}

pub fn is_locked() -> bool {
    LOCKED.with(|l| l.get())
}

/// Logged out: nothing is locked any more.
pub fn clear_locked() {
    LOCKED.with(|l| l.set(false));
}

/// The app is about to open something else (browser, calendar, file dialog): coming straight back
/// doesn't ask for the PIN again, unless the trip takes more than 5 minutes.
pub fn expect_return() {
    EXPECT_RETURN.with(|e| e.set(now()));
}

/// The app lock is on and the lock-again time has passed while away.
pub fn expired() -> bool {
    let since = LEFT_AT.with(|l| l.get());
    if !lock::enabled() || since == 0.0 {
        return false;
    }
    let after = prefs::load().lock_after();
    if after < 0 {
        return false;
    }
    let limit = if EXEMPT.with(|e| e.get()) { after.max(300) } else { after } as f64;
    now() - since >= limit
}

pub fn left_app() {
    if LEFT_AT.with(|l| l.get()) != 0.0 {
        return;
    }
    let trip = EXPECT_RETURN.with(|e| e.replace(0.0));
    let n = now();
    let exempt = trip > 0.0 && n - trip < 5.0;
    EXEMPT.with(|e| e.set(exempt));
    LEFT_AT.with(|l| l.set(n));
    if exempt {
        return;
    }
    // "As soon as you leave": lock before the app is hidden, so the key is gone in the background.
    if lock::enabled() && prefs::load().lock_after() == 0 {
        if let Some(w) = Window::current() {
            lock_now(&w);
        }
    }
}

pub fn returned(win: &Window) {
    let was_away = LEFT_AT.with(|l| l.get()) != 0.0;
    let exp = expired();
    LEFT_AT.with(|l| l.set(0.0));
    EXEMPT.with(|e| e.set(false));
    EXPECT_RETURN.with(|e| e.set(0.0));
    if !is_locked() && exp {
        lock_now(win);
    } else if is_locked() && was_away && win.layers().visible_child_name().as_deref() == Some("lock") {
        // Offer the fingerprint again on every return.
        if let Some(f) = OFFER.with(|o| o.borrow().clone()) {
            f();
        }
    }
}

thread_local! {
    static OFFER: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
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

/// Shows the lock screen over everything (open dialogs close; pages stay underneath).
pub fn show(win: &Window) {
    LOCKED.with(|l| l.set(true));
    if let Some(d) = win.widget().visible_dialog() {
        d.force_close();
    }
    let screen = lock_screen(win);
    set_layer(win, &screen);
}

fn set_layer(win: &Window, w: &impl IsA<gtk::Widget>) {
    let layers = win.layers();
    if let Some(old) = layers.child_by_name("lock") {
        layers.remove(&old);
    }
    layers.add_named(w, Some("lock"));
    layers.set_visible_child_name("lock");
}

fn hide_layer(win: &Window) {
    let layers = win.layers();
    layers.set_visible_child_name("app");
    if let Some(old) = layers.child_by_name("lock") {
        layers.remove(&old);
    }
    OFFER.with(|o| o.replace(None));
}

/// The vault is open (PIN or fingerprint): read a sealed sign-in again and show the app.
fn unlocked(win: &Window) {
    LOCKED.with(|l| l.set(false));
    hide_layer(win);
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

struct Pad {
    root: gtk::Box,
    message: gtk::Label,
    dots: gtk::Box,
    confirm: gtk::Button,
    finger: gtk::Button,
    bottom: gtk::Box,
    pin: RefCell<String>,
    busy: Cell<bool>,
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
        root.append(&message);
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
        confirm.set_visible(false);
        let bottom = util::vbox(4);
        bottom.set_halign(gtk::Align::Center);
        let pad = Rc::new(Pad { root: root.clone(), message, dots, confirm: confirm.clone(), finger: finger.clone(), bottom: bottom.clone(), pin: RefCell::new(String::new()), busy: Cell::new(false), min_dots: Cell::new(lock::PIN_MIN), on_digit: RefCell::new(None), on_confirm: RefCell::new(None) });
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
                p.pin.borrow_mut().pop();
                p.redraw();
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
        let p = Rc::downgrade(&pad);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(p) = p.upgrade() else { return glib::Propagation::Proceed };
            if let Some(c) = key.to_unicode().filter(|c| c.is_ascii_digit()) {
                p.digit(&c.to_string());
                return glib::Propagation::Stop;
            }
            match key {
                gtk::gdk::Key::BackSpace => {
                    p.pin.borrow_mut().pop();
                    p.redraw();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    let pin = p.pin.borrow().clone();
                    if p.confirm.is_visible() {
                        if let Some(c) = { let v = p.on_confirm.borrow().clone(); v } {
                            c(&pin);
                        }
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        root.add_controller(keys);
        root.set_focusable(true);
        pad.redraw();
        pad
    }

    fn digit(&self, d: &str) {
        if self.busy.get() || self.pin.borrow().len() >= lock::PIN_MAX {
            return;
        }
        self.pin.borrow_mut().push_str(d);
        self.redraw();
        if let Some(f) = { let v = self.on_digit.borrow().clone(); v } {
            let pin = self.pin.borrow().clone();
            f(&pin);
        }
    }

    fn clear(&self) {
        self.pin.borrow_mut().clear();
        self.confirm.set_visible(false);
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

    fn say(&self, text: &str, error: bool) {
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
                let r = rt::run(async move { lock::unlock_with_pin(&pin).await }).await;
                pad.busy.set(false);
                match r {
                    lock::PinResult::Ok => unlocked(&w),
                    lock::PinResult::Unavailable => {
                        pad.clear();
                        pad.say(t("Can't read the keyring. Unlock it and try again."), true);
                    }
                    lock::PinResult::KeyGone => {
                        pad.clear();
                        pad.say(t("What this phone kept to check your PIN with is gone, so no PIN can be checked. Your PIN isn't wrong. \"Forgot PIN?\" starts over."), true);
                    }
                    _ => {
                        pad.clear();
                        pad.say(t("Wrong PIN"), true);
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
                pad.confirm.set_visible(pin.len() >= lock::PIN_MIN && pin.len() != saved);
                if pin.len() == saved {
                    submit(pin);
                }
            }
        })));
    }
    pad.on_confirm.replace(Some(submit));
    pad.confirm.set_label(t("Done"));
    // Fingerprint unlock, offered straight away and on every return.
    let can_bio = lock::bio_enabled() && !pin_due;
    pad.finger.set_visible(can_bio);
    let offer: Rc<dyn Fn()> = {
        let (p, w) = (Rc::downgrade(&pad), win.clone());
        Rc::new(move || {
            let Some(pad) = p.upgrade() else { return };
            if pad.busy.get() || !lock::bio_enabled() || lock::pin_required() {
                return;
            }
            pad.busy.set(true);
            pad.say(t("Use fingerprint"), false);
            let w = w.clone();
            rt::spawn_local(async move {
                let ok = lock::verify_fingerprint().await && rt::run(lock::unlock_with_bio()).await;
                pad.busy.set(false);
                if ok {
                    unlocked(&w);
                } else if !lock::bio_enabled() {
                    pad.say(t("A fingerprint was added or removed. Unlock with your PIN, then turn fingerprint unlock on again."), true);
                } else {
                    pad.say(t("Couldn't unlock with your fingerprint. Use your PIN."), true);
                }
            });
        })
    };
    {
        let offer = offer.clone();
        pad.finger.connect_clicked(move |_| offer());
    }
    if can_bio {
        OFFER.with(|o| o.replace(Some(offer.clone())));
        glib::idle_add_local_once(move || offer());
    }
    let forgot = util::button(t("Forgot PIN?"), &["flat", "dim-label"]);
    let w = win.clone();
    let p = Rc::downgrade(&pad);
    forgot.connect_clicked(move |_| {
        let (w, p) = (w.clone(), p.clone());
        util::confirm(t("Forgot your PIN?"), Some(t("The PIN can't be recovered, because your login is encrypted with it. FrigateCtrl will log out and forget the server, the app lock and anything kept from the server. Your Frigate server isn't changed. If your phone has a screen lock, you'll confirm with it first.")), t("Log out and reset"), true, move || {
            let (w, p) = (w.clone(), p.clone());
            rt::spawn_local(async move {
                // Only the phone's owner may reset it: confirm with the phone's password first.
                match lock::confirm_owner().await {
                    Some(false) => {
                        if let Some(p) = p.upgrade() {
                            p.say(t("Couldn't show the screen lock prompt"), true);
                        }
                    }
                    _ => reset(&w),
                }
            });
        });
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

/// "Forgot PIN?" confirmed: written down first, then FrigateCtrl logs out, then the lock goes off.
/// Cut off halfway, it is finished at the next start.
fn reset(win: &Window) {
    let w = win.clone();
    rt::spawn_local(async move {
        if crate::data::reset::begin() {
            crate::ui::window::forget_server_data();
        }
        if !rt::run(crate::data::reset::run()).await {
            w.toast(t("Couldn't delete everything, so the app lock stays on. Try again."));
            return;
        }
        LOCKED.with(|l| l.set(false));
        hide_layer(&w);
        w.log_out();
    });
}

/// Turning the lock on, changing the PIN, or turning it off (from Settings).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PinRequest {
    Enable,
    Change,
    Disable,
}

pub fn request(win: &Window, req: PinRequest, done: impl Fn(bool) + 'static) {
    let (title, intro) = match req {
        PinRequest::Enable => (t("Choose an app PIN"), f("At least {a0} digits, different from your phone's PIN. If you forget it, the only way back in is to log out and log in again.", &[("a0", &lock::PIN_MIN as &dyn std::fmt::Display)])),
        PinRequest::Change => (t("Change app PIN"), f("At least {a0} digits, different from your phone's PIN.", &[("a0", &lock::PIN_MIN as &dyn std::fmt::Display)])),
        PinRequest::Disable => (t("Turn off app lock"), t("Enter your app PIN to turn the lock off.").to_string()),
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
            pad.confirm.set_label(if s == 2 || (s == 0 && req == PinRequest::Disable) { t("Done") } else { t("Next") });
        })
    };
    prompt(&pad);
    {
        let p = Rc::downgrade(&pad);
        pad.on_digit.replace(Some(Rc::new(move |pin: &str| {
            if let Some(pad) = p.upgrade() {
                pad.confirm.set_visible(pin.len() >= lock::PIN_MIN);
            }
        })));
    }
    let finish: Rc<dyn Fn(String)> = {
        let (w, p, done) = (win.clone(), Rc::downgrade(&pad), done.clone());
        Rc::new(move |pin: String| {
            let Some(pad) = p.upgrade() else { return };
            pad.busy.set(true);
            let (w, done) = (w.clone(), done.clone());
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
                            session::disable_lock().await
                        }
                    }
                })
                .await;
                pad.busy.set(false);
                if !ok {
                    pad.clear();
                    pad.say(if req == PinRequest::Disable { t("This phone's keyring didn't answer, so nothing was changed. Try again.") } else { t("Couldn't save the PIN. Try again.") }, true);
                    return;
                }
                if req == PinRequest::Enable {
                    LOCKED.with(|l| l.set(false));
                }
                hide_layer(&w);
                done(true);
            });
        })
    };
    let next: Rc<dyn Fn(&str)> = {
        let (p, step, first, prompt) = (Rc::downgrade(&pad), step.clone(), first.clone(), prompt.clone());
        Rc::new(move |pin: &str| {
            let Some(pad) = p.upgrade() else { return };
            if pad.busy.get() || pin.len() < lock::PIN_MIN {
                return;
            }
            match step.get() {
                0 => {
                    pad.busy.set(true);
                    let entered = pin.to_string();
                    let (p2, step, prompt, finish) = (pad.clone(), step.clone(), prompt.clone(), finish.clone());
                    rt::spawn_local(async move {
                        let e = entered.clone();
                        let r = rt::run(async move { lock::unlock_with_pin(&e).await }).await;
                        p2.busy.set(false);
                        p2.clear();
                        if r == lock::PinResult::Ok {
                            if req == PinRequest::Disable {
                                finish(entered);
                            } else {
                                step.set(1);
                                prompt(&p2);
                            }
                        } else if r == lock::PinResult::Unavailable {
                            p2.say(t("Can't read the keyring. Unlock it and try again."), true);
                        } else if r == lock::PinResult::KeyGone {
                            p2.say(t("What this phone kept to check your PIN with is gone, so no PIN can be checked. Your PIN isn't wrong. \"Forgot PIN?\" starts over."), true);
                        } else {
                            p2.say(t("Wrong PIN"), true);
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
                        return;
                    }
                    first.replace(pin.to_string());
                    step.set(2);
                    pad.clear();
                    prompt(&pad);
                }
                _ => {
                    if *first.borrow() != pin {
                        first.replace(String::new());
                        step.set(1);
                        pad.clear();
                        pad.say(t("The PINs didn't match. Start again."), true);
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
    set_layer(win, &wrapper);
}
