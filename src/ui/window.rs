// SPDX-License-Identifier: GPL-3.0-only
//! The window: setup or the tabs, pages pushed on top, the app lock over everything, and the
//! one-time prompts about the server's trust (MainActivity.kt, SecurityDialogs.kt).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use adw::prelude::*;
use gtk::glib;

use crate::api::{self, frigate};
use crate::data::{clips, lock, prefs, session};
use crate::i18n::t;
use crate::rt;
use crate::ui::{home, img, setup, util};

#[derive(Clone)]
pub struct Window(Rc<Inner>);

struct Inner {
    win: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    tabs: RefCell<Option<adw::ViewStack>>,
    /// The tabs are built (configured and unlocked once).
    ready: Cell<bool>,
    /// A route waiting for the app to be set up and unlocked.
    pending_route: RefCell<Option<String>>,
    trust_prompt: Cell<bool>,
    /// [Window::keep_loading] is at it.
    loading: Cell<bool>,
    /// [Window::load_now] is at it.
    asking: Cell<bool>,
    refreshers: RefCell<Vec<std::rc::Weak<dyn Fn()>>>,
    /// Keeping the screen on while watching (Android's keepScreenOn).
    inhibit: Cell<u32>,
    inhibit_count: Cell<u32>,
}

thread_local! {
    static CURRENT: RefCell<Option<Window>> = const { RefCell::new(None) };
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&nav));
        let win = adw::ApplicationWindow::builder().application(app).title("FrigateCtrl").default_width(420).default_height(860).width_request(360).height_request(120).build();
        crate::ui::cover::install(&win, &toasts);
        crate::ui::calm::dialogs(&win);
        crate::ui::inview::pages(&win);
        crate::ui::touchtext::install(&win);
        crate::rt::watch_touch(&win);
        // With alerts on, closing the window keeps FrigateCtrl checking in the background.
        win.connect_close_request(|w| {
            let p = prefs::load();
            if p.notify_enabled && p.run_in_background && session::configured() {
                w.set_visible(false);
                crate::ui::lock::left_app();
                if let Some(me) = Window::current() {
                    // Nothing of the cameras keeps streaming behind a hidden window.
                    me.0.nav.pop_to_tag("home");
                }
                glib::Propagation::Stop
            } else {
                if let Some(a) = w.application() {
                    a.quit();
                }
                glib::Propagation::Proceed
            }
        });
        // The app lock: note when FrigateCtrl goes to the background, lock again when it's back.
        win.connect_is_active_notify(|w| {
            if let Some(me) = Window::current() {
                if !w.is_active() {
                    crate::ui::lock::left_app();
                } else {
                    crate::ui::lock::returned(&me);
                    // Back in the app: a keyring that is locked may ask for its password again.
                    if session::silent() || session::unsaved() {
                        crate::data::guard::ask_again();
                        me.keep_loading();
                    }
                }
            }
        });
        win.connect_visible_notify(|w| {
            if !w.is_visible() {
                crate::ui::lock::left_app();
            }
        });
        // Closed screens are freed (release.rs).
        crate::ui::release::watch(&win, &nav);
        // Test builds: FRIGATECTRL_TEST_CLOSE=<secs> closes the window after that long (idle measurements).
        #[cfg(feature = "testhooks")]
        if let Some(secs) = std::env::var("FRIGATECTRL_TEST_CLOSE").ok().and_then(|v| v.parse::<u32>().ok()) {
            let w = win.downgrade();
            gtk::glib::timeout_add_seconds_local_once(secs, move || {
                if let Some(w) = w.upgrade() {
                    gtk::prelude::GtkWindowExt::close(&w);
                }
            });
        }
        let this = Self(Rc::new(Inner {
            win,
            nav,
            toasts,
            tabs: RefCell::new(None),
            ready: Cell::new(false),
            loading: Cell::new(false),
            asking: Cell::new(false),
            pending_route: RefCell::new(None),
            trust_prompt: Cell::new(false),
            refreshers: RefCell::new(vec![]),
            inhibit: Cell::new(0),
            inhibit_count: Cell::new(0),
        }));
        CURRENT.with(|c| c.replace(Some(this.clone())));
        // For checking prompts on a device: FRIGATECTRL_ANSWER=ok answers open dialogs with that response.
        if let Ok(answer) = crate::test_env("FRIGATECTRL_ANSWER") {
            let w = this.clone();
            glib::timeout_add_seconds_local(3, move || {
                if let Some(d) = w.0.win.visible_dialog().and_downcast::<adw::AlertDialog>() {
                    tracing::info!("answering {:?} with {answer}", d.heading());
                    d.close_response();
                    d.emit_by_name::<()>("response", &[&answer]);
                    d.force_close();
                }
                glib::ControlFlow::Continue
            });
        }
        // Keep the app (and its checks) running with the window closed.
        std::mem::forget(app.hold());
        this
    }

    pub fn current() -> Option<Window> {
        CURRENT.with(|c| c.borrow().clone())
    }
    pub fn present(&self) {
        crate::ui::lock::before_showing(self);
        self.0.win.present();
        crate::saved::later();
    }
    pub fn widget(&self) -> &adw::ApplicationWindow {
        &self.0.win
    }
    pub fn nav(&self) -> &adw::NavigationView {
        &self.0.nav
    }
    pub fn push(&self, p: &adw::NavigationPage) {
        self.0.nav.push(p);
    }
    pub fn pop(&self) {
        self.0.nav.pop();
    }
    /// Shows a toast, above the floating tab bar when the tabs show (Android's snackbar sits over
    /// the bottom bar).
    fn lift_toasts(&self) {
        let tabs = self.0.nav.visible_page().and_then(|p| p.tag()).is_some_and(|t| t == "home");
        if tabs {
            self.0.toasts.add_css_class("above-bar");
        } else {
            self.0.toasts.remove_css_class("above-bar");
        }
    }
    pub fn toast(&self, text: &str) {
        self.lift_toasts();
        let text = text.to_string();
        crate::ui::says::say(&self.0.win, &self.0.toasts, move || message(&text));
    }
    pub fn set_tabs(&self, s: Option<adw::ViewStack>) {
        self.0.tabs.replace(s);
    }
    pub fn select_tab(&self, name: &str) {
        if let Some(s) = self.0.tabs.borrow().as_ref() {
            s.set_visible_child_name(name);
        }
        self.0.nav.pop_to_tag("home");
    }
    pub fn is_ready(&self) -> bool {
        self.0.ready.get()
    }
    /// Something to refresh after an alert check (the hero card's count).
    /// `owner` keeps `f`; it goes with the owner's screen.
    pub fn add_refresher(&self, owner: &impl IsA<gtk::Widget>, f: Rc<dyn Fn()>) {
        let mut l = self.0.refreshers.borrow_mut();
        l.retain(|f| f.strong_count() > 0);
        l.push(crate::ui::release::tie(owner, f));
    }
    pub fn refresh_all(&self) {
        let list: Vec<Rc<dyn Fn()>> = self.0.refreshers.borrow().iter().filter_map(|f| f.upgrade()).collect();
        for f in list {
            f();
        }
    }

    /// Keeps the screen on while `w` is shown (live view, History), when that's chosen in Settings.
    pub fn keep_awake_while_shown(&self, w: &impl IsA<gtk::Widget>) {
        let me = self.clone();
        w.connect_map(move |_| {
            if !prefs::load().keep_awake {
                return;
            }
            let n = me.0.inhibit_count.get() + 1;
            me.0.inhibit_count.set(n);
            if n == 1 {
                if let Some(app) = me.0.win.application() {
                    let c = app.inhibit(Some(&me.0.win), gtk::ApplicationInhibitFlags::IDLE | gtk::ApplicationInhibitFlags::SUSPEND, Some(t("Keep screen on")));
                    me.0.inhibit.set(c);
                }
            }
        });
        let me = self.clone();
        w.connect_unmap(move |_| {
            let n = me.0.inhibit_count.get();
            if n == 0 {
                return;
            }
            me.0.inhibit_count.set(n - 1);
            if n == 1 {
                if let Some(app) = me.0.win.application() {
                    let c = me.0.inhibit.replace(0);
                    if c != 0 {
                        app.uninhibit(c);
                    }
                }
            }
        });
    }

    pub fn start(&self, show: bool) {
        // The lock first: how long the rest takes, or what of it can't be read, makes no difference to it.
        if lock::enabled() {
            crate::ui::lock::show(self);
        }
        self.0.nav.replace(&[util::bare_page("FrigateCtrl", &util::spinner())]);
        let this = self.clone();
        crate::saved::on_failure(move || {
            let now = this.widget().is_visible() && !crate::ui::lock::is_locked();
            if now {
                this.toast(t("This couldn't be saved. Is this phone's storage full?"));
            }
            now
        });
        let this = self.clone();
        crate::notify::on_checked(move || this.refresh_all());
        let this = self.clone();
        rt::spawn_local(async move {
            // A keyring that takes long doesn't hold up the app: what needs the login follows it.
            let first = rt::rt().spawn(session::load());
            if !matches!(rt::run(async move { tokio::time::timeout(std::time::Duration::from_secs(2), first).await }).await, Ok(Ok(true))) {
                this.keep_loading();
            }
            if session::configured() {
                crate::notify::schedule();
                crate::notify::check_now(None);
            }
            if !show && !this.0.ready.get() {
                // Started at login for alerts: nothing to draw until the window is opened (and unlocked).
                this.0.nav.replace(&[util::bare_page("FrigateCtrl", &gtk::Box::new(gtk::Orientation::Vertical, 0))]);
            }
            // (Locked: unlocking goes on from here.)
            if !crate::ui::lock::is_locked() {
                tell_unreadable(this.widget());
                crate::saved::later();
                this.after_unlock();
            }
        });
    }

    /// Asks a keyring that didn't answer again and again, ever less often (up to once a minute),
    /// until the saved login is known (or a new one saved); then everything open loads again.
    pub fn keep_loading(&self) {
        if self.0.loading.replace(true) {
            return;
        }
        let this = self.clone();
        rt::spawn_local(async move {
            let mut wait = 5;
            while !rt::run(session::load()).await {
                glib::timeout_future_seconds(wait).await;
                wait = (wait * 2).min(60);
            }
            this.0.loading.set(false);
            if session::configured() && !crate::ui::lock::is_locked() {
                this.refresh_all();
                crate::notify::check_now(None);
            }
        });
    }

    /// "Retry" by hand while the keyring hasn't said what the saved login is: it is asked at once, also when its question was
    /// refused before ([keep_loading] may only try again in a minute).
    pub fn load_now(&self) {
        if !(session::silent() || session::unsaved()) || self.0.asking.replace(true) {
            return;
        }
        crate::data::guard::ask_again();
        let this = self.clone();
        rt::spawn_local(async move {
            let known = rt::run(session::load()).await;
            this.0.asking.set(false);
            if known && session::configured() && !crate::ui::lock::is_locked() {
                this.refresh_all();
                crate::notify::check_now(None);
            }
        });
    }

    /// The setup screen, first start or "Server & login" (`editing`).
    pub fn show_setup(&self, editing: bool) {
        if editing {
            self.push(&setup::page(self, true));
            return;
        }
        self.0.ready.set(false);
        self.set_tabs(None);
        self.0.nav.replace(&[setup::page(self, false)]);
    }

    /// Set up (or unlocked for the first time): the tabs.
    pub fn after_unlock(&self) {
        if self.0.ready.get() {
            self.take_pending();
            return;
        }
        if !session::configured() {
            self.show_setup(false);
            return;
        }
        self.0.ready.set(true);
        self.0.nav.replace(&[home::page(self)]);
        crate::notify::schedule();
        self.trust_prompts();
        // With the login sealed by the app lock, alert checks waited while locked: catch up.
        if prefs::load().notify_enabled && session::sealed() {
            crate::notify::check_now(None);
        }
        self.take_pending();
    }

    /// After saving the server on the setup screen.
    pub fn set_up_done(&self) {
        self.0.ready.set(false);
        frigate::forget_cached();
        img::clear();
        self.after_unlock();
    }

    /// Log out: the server, the login, the app lock and everything kept from the server go.
    pub fn log_out(&self) {
        let w = self.clone();
        rt::spawn_local(async move {
            // On this phone first: otherwise the login would be back at the next start.
            if !rt::run(session::let_go()).await {
                util::toast(t("Couldn't log out, because nothing could be saved. Is this phone's storage full?"));
                return;
            }
            w.show_setup(false);
            let unlocked = rt::run(async {
                let _ = session::forget().await;
                !lock::enabled() || lock::disable().await
            })
            .await;
            if unlocked {
                crate::ui::lock::clear_locked();
            } else {
                util::toast(t("You're logged out, but the app lock is still on: this phone's keyring didn't answer."));
            }
            forget_server_data();
        });
    }

    pub(crate) fn watch(&self) {
        let a = api::api();
        if self.0.ready.get() && a.cert_changed.load(Ordering::SeqCst) && !self.0.trust_prompt.get() && !crate::ui::lock::is_locked() {
            self.trust_prompts();
        }
    }

    /// Confirm a saved http address once; pin the certificate for a server that had "Allow self-signed
    /// certificate" on but no pin yet; trust it again after it changed.
    pub fn trust_prompts(&self) {
        let s = session::server();
        let a = api::api();
        let host = api::host_of(&s.base_url);
        if s.is_http() && !s.http_ack {
            self.0.trust_prompt.set(true);
            let this = self.clone();
            setup::http_warning(&host, Some(t("FrigateCtrl now asks before using a server without encryption.")), move |ok| {
                this.0.trust_prompt.set(false);
                if ok {
                    session::acknowledge_http();
                    this.refresh_all();
                } else {
                    this.show_setup(true);
                }
            });
            return;
        }
        let changed = a.cert_changed.load(Ordering::SeqCst);
        let needs_pin = s.allow_insecure && s.pinned_cert.is_empty() && !s.is_http();
        if !(changed || needs_pin) {
            return;
        }
        self.0.trust_prompt.set(true);
        let this = self.clone();
        let base = s.base_url.clone();
        rt::spawn_local(async move {
            let b2 = base.clone();
            let fp = rt::run(async move { api::tls::fetch_fingerprint(&b2).await }).await;
            let fp = match fp {
                Ok(fp) => fp,
                Err(e) => {
                    let w = this.clone();
                    util::confirm(t("Couldn't check the certificate"), Some(&crate::i18n::f("FrigateCtrl needs to confirm your server's certificate once, but couldn't reach {a0}: {a1}", &[("a0", &host as &dyn std::fmt::Display), ("a1", &crate::plain::cause(&format!("{e:#}")) as &dyn std::fmt::Display)])), t("Retry"), false, move || {
                        w.0.trust_prompt.set(false);
                        w.trust_prompts();
                    });
                    return;
                }
            };
            let w = this.clone();
            let fp2 = fp.clone();
            let intro = if needs_pin && !changed { Some(t("\"Allow self-signed certificate\" used to accept any certificate. FrigateCtrl now pins your server's certificate instead, so confirm it once.")) } else { None };
            setup::cert_dialog(&host, &fp2, changed, intro, move |ok| {
                if ok {
                    session::pin_saved_server(&fp);
                    w.refresh_all();
                } else {
                    // Asked once per run, like "Not now" on Android.
                    api::api().cert_changed.store(false, Ordering::SeqCst);
                }
                w.0.trust_prompt.set(false);
            });
        });
    }

    // ---------- opening things ----------

    /// "camera:<name>", "review:<camera>:<time>", "wall:<group>", "birdseye", "exports", "explore", "faces", "health".
    pub fn open_route(&self, route: &str) {
        if !self.0.ready.get() || crate::ui::lock::is_locked() {
            self.0.pending_route.replace(Some(route.to_string()));
            return;
        }
        if let Some(cam) = route.strip_prefix("camera:") {
            self.0.nav.pop_to_tag("home");
            self.push(&crate::ui::camera::page(self, cam));
        } else if let Some(rest) = route.strip_prefix("review:") {
            let (cam, at) = rest.rsplit_once(':').unwrap_or((rest, ""));
            let at = at.parse::<f64>().ok();
            self.0.nav.pop_to_tag("home");
            self.push(&crate::ui::camera::page(self, cam));
            self.push(&crate::ui::history::page(self, cam, at));
        } else if route == "faces" {
            self.push(&crate::ui::faces::page(self));
        } else if route == "birdseye" {
            self.push(&crate::ui::wall::page(self, true, None));
        } else if let Some(g) = route.strip_prefix("wall:") {
            self.push(&crate::ui::wall::page(self, false, (!g.is_empty()).then(|| g.to_string())));
        } else {
            self.select_tab(route);
        }
    }

    /// Opens what waited for setup or unlocking.
    pub fn take_pending(&self) {
        if !self.0.ready.get() || crate::ui::lock::is_locked() {
            return;
        }
        if let Some(r) = self.0.pending_route.take() {
            self.open_route(&r);
        }
    }
}

/// Logged out: checks, notifications, cached pictures and temporary clips of this server go.
pub fn forget_server_data() {
    crate::notify::sign_out();
    prefs::reset_for_logout();
    frigate::forget_cached();
    img::clear();
    std::thread::spawn(|| clips::cleanup(true));
}

/// The TLS check saw a changed certificate (called on the main thread): ask to trust it again now, or
/// when the window is ready and unlocked (see [Window::watch]'s callers).
pub fn cert_changed() {
    if let Some(w) = Window::current() {
        w.watch();
    }
}

/// Says once what of the app's own files couldn't be read.
pub fn tell_unreadable(win: &impl IsA<gtk::Widget>) {
    // Behind the app lock the note stays where it is: unlocking calls this again.
    if win.as_ref().downcast_ref::<adw::ApplicationWindow>().is_some_and(crate::ui::cover::shown) {
        return;
    }
    crate::ui::unreadable::tell(win, &[
        (session::path(), t("Your Frigate server: its address may be missing. Log in again if FrigateCtrl asks for it.")),
        (prefs::path(), t("Settings: some are back to what they were at the start. Check them, notifications too.")),
        (crate::notify::state_path(), t("Alerts: which ones were already shown may be gone, so one may come twice.")),
        (lock::lost_file(), t("App lock: what it saved was damaged, so the lock is off now. Set a PIN again.")),
    ]);
}

/// A message: long text on several lines, never wider than the screen.
fn message(text: &str) -> adw::Toast {
    // A long text wraps instead of being cut off at the edge of the message.
    let t = adw::Toast::new("");
    // Fewer characters a line when the text is large, or the message is measured wider than the
    // screen, too low for its lines, and the first and last line are cut off.
    let chars = (30.0 * 98304.0 / gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304) as f64) as i32;
    let label = gtk::Label::builder().label(text).wrap(text.chars().count() as i32 > chars).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(chars).justify(gtk::Justification::Center).build();
    t.set_custom_title(Some(&label));
    t.set_timeout(4);
    t
}
