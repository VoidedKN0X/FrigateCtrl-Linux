// SPDX-License-Identifier: GPL-3.0-only
//! FrigateCtrl for Linux phones: watch and review your Frigate NVR cameras, on GTK4/libadwaita.

// (zbus 6.12 nests its types deeper than the compiler follows by default.)
#![recursion_limit = "256"]

mod plain;
mod api;
mod data;
mod direct;
mod haptic;
mod i18n;
#[allow(dead_code)]
mod intact;
mod picsize;
mod media;
mod notify;
mod ntfyctrl;
mod refused;
mod rt;
mod saved;
mod theme;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gtk::{gio, glib};

/// Started at login with --background: check for alerts without opening the window.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

pub const APP_ID: &str = "com.vknxworks.FrigateCtrl";

/// The application id in use: FRIGATECTRL_TEST=1 runs a test instance under its own id (own D-Bus
/// name and keyring items), so it never talks to your running FrigateCtrl or its secrets.
pub fn app_id() -> &'static str {
    static ID: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    if !cfg!(any(test, feature = "testhooks")) {
        return APP_ID;
    }
    ID.get_or_init(|| if crate::test_env("FRIGATECTRL_TEST").is_ok_and(|v| v == "1") { "com.vknxworks.FrigateCtrl.Test" } else { APP_ID })
}


/// Test runs only (the `testhooks` feature, and unit tests): an environment hook. Release builds
/// never read these (and don't contain their names).
#[allow(dead_code)]
pub fn test_env(name: &str) -> Result<String, std::env::VarError> {
    if cfg!(any(test, feature = "testhooks")) { std::env::var(name) } else { Err(std::env::VarError::NotPresent) }
}

/// [test_env] for `var_os`.
#[allow(dead_code)]
pub fn test_env_os(name: &str) -> Option<std::ffi::OsString> {
    if cfg!(any(test, feature = "testhooks")) { std::env::var_os(name) } else { None }
}

fn main() -> glib::ExitCode {
    // The main thread owns the main context from here on: a thread that is ready before run() starts would take it otherwise, and the app wouldn't open.
    let context = gtk::glib::MainContext::default();
    let _main = context.acquire();
    // Before any thread is there.
    direct::keep();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .init();
    data::guard::harden_process();
    let _ = rt::rt();
    // How the lock's file is, before anything is written.
    data::lock::init();
    refused::keep_in(data::prefs::data_dir().join("refused"));
    // "Forgot PIN?" that was cut off is finished before anything shows.
    if data::reset::pending() {
        rt::rt().block_on(data::reset::run());
    }
    // The app lock's state in the keyring and in the app's files are brought in line, off the start
    // path (it asks the keyring). A lock that was taken off by deleting a file comes back on.
    std::thread::spawn(|| {
        let turned_on = rt::rt().block_on(data::lock::reconcile());
        glib::MainContext::default().invoke(move || ui::lock::settled(turned_on));
    });
    gio::resources_register_include!("frigatectrl.gresource").expect("bundled resources");
    let app = adw::Application::builder().application_id(app_id()).build();
    app.connect_startup(|app| {
        // The phone locks its screen or goes to sleep: FrigateCtrl locks with it.
        data::guard::on_screen_lock(|| {
            if let Some(w) = ui::window::Window::current() {
                ui::lock::lock_now(&w);
            }
        });
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&d).add_resource_path("/com/vknxworks/FrigateCtrl/icons");
        }
        let p = data::prefs::load();
        // Test hook: FRIGATECTRL_TEST_FONT / CTRL_FONT_SCALE=1.25 scales every text like the phone's text size setting.
        #[cfg(feature = "testhooks")]
        ui::soak::font("FRIGATECTRL_TEST_FONT");
        theme::init("/com/vknxworks/FrigateCtrl", &p.theme, p.wallpaper_colour, p.reduce_transparency);
        install_actions(app);
        // NtfyCtrl wakes FrigateCtrl for a push or a due check (see ntfyctrl.rs).
        ntfyctrl::install_action(app, notify::on_wake);
        // Temporary shared clips from an earlier run go.
        std::thread::spawn(|| {
            data::clips::cleanup(false);
            notify::clean_pictures(false);
        });
    });
    app.connect_activate(|app| activate(app, !BACKGROUND.swap(false, Ordering::SeqCst)));
    let mut args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--background") {
        args.remove(i);
        BACKGROUND.store(true, Ordering::SeqCst);
    }
    app.run_with_args(&args)
}

fn activate(app: &adw::Application, show: bool) {
    // Started at login while NtfyCtrl does the background work: hand over (the registration is
    // brought up to date, the own autostart entry goes) and end.
    if !show && ui::window::Window::current().is_none() && !data::prefs::load().run_in_background {
        // Started at login from an entry left behind while "Run in the background" is off: tidy up, end.
        notify::schedule();
        return;
    }
    if !show && ui::window::Window::current().is_none() && ntfyctrl::in_use() {
        notify::schedule();
        return;
    }
    if show {
        notify::withdraw_refused();
        notify::window_shown();
    }
    if let Some(w) = ui::window::Window::current() {
        if show {
            // Somebody is here: a password that was refused goes out once more.
            if !w.widget().is_visible() {
                refused::start_anew();
            }
            w.present();
        }
        return;
    }
    if show {
        refused::start_anew();
    }
    let win = ui::window::Window::new(app);
    if show {
        win.present();
    }
    win.start(show);
}

fn install_actions(app: &adw::Application) {
    // A tapped alert: that camera's History a few seconds before it (camera, start, review id, secret).
    let open = gio::SimpleAction::new("open-review", Some(glib::VariantTy::new("(sdss)").unwrap()));
    let a = app.clone();
    open.connect_activate(move |_, p| {
        let Some((camera, time, review, secret)) = p.and_then(|v| v.get::<(String, f64, String, String)>()) else { return };
        if !notify::check_secret(&secret) || !data::prefs::camera_name_ok(&camera) {
            return;
        }
        notify::withdraw(&review);
        // Tapped after the process that posted it ended (NtfyCtrl started FrigateCtrl for the tap):
        // the window first; the route waits until it's ready.
        if ui::window::Window::current().is_none() {
            activate(&a, true);
        }
        if let Some(w) = ui::window::Window::current() {
            w.present();
            w.open_route(&format!("review:{camera}:{time}"));
        }
    });
    app.add_action(&open);
    // The notification's buttons: (camera, review id, secret).
    let reviewed = gio::SimpleAction::new("mark-reviewed", Some(glib::VariantTy::new("(sss)").unwrap()));
    reviewed.connect_activate(|_, p| {
        if let Some((c, r, s)) = p.and_then(|v| v.get::<(String, String, String)>()) {
            notify::mark_reviewed(c, r, s);
        }
    });
    app.add_action(&reviewed);
    let snooze = gio::SimpleAction::new("snooze-camera", Some(glib::VariantTy::new("(sss)").unwrap()));
    snooze.connect_activate(|_, p| {
        if let Some((c, r, s)) = p.and_then(|v| v.get::<(String, String, String)>()) {
            notify::snooze(c, r, s);
        }
    });
    app.add_action(&snooze);
    // Runs an alert check straight away (also from outside: gapplication action com.vknxworks.FrigateCtrl check-now).
    let check = gio::SimpleAction::new("check-now", None);
    check.connect_activate(|_, _| notify::check_now(None));
    app.add_action(&check);
    let quit = gio::SimpleAction::new("quit", None);
    let a = app.clone();
    quit.connect_activate(move |_, _| a.quit());
    app.add_action(&quit);
}
