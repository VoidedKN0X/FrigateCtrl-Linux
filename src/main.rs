// SPDX-License-Identifier: GPL-3.0-only
//! FrigateCtrl for Linux phones: watch and review your Frigate NVR cameras, on GTK4/libadwaita.

mod api;
mod data;
mod i18n;
mod media;
mod notify;
mod ntfyctrl;
mod rt;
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
    ID.get_or_init(|| if std::env::var("FRIGATECTRL_TEST").is_ok_and(|v| v == "1") { "com.vknxworks.FrigateCtrl.Test" } else { APP_ID })
}

fn main() -> glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("FRIGATECTRL_LOG").unwrap_or_else(|_| "warn,frigatectrl=info".into()))
        .init();
    let _ = rt::rt();
    gio::resources_register_include!("frigatectrl.gresource").expect("bundled resources");
    let app = adw::Application::builder().application_id(app_id()).build();
    app.connect_startup(|app| {
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&d).add_resource_path("/com/vknxworks/FrigateCtrl/icons");
        }
        let p = data::prefs::load();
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
    if !show && ui::window::Window::current().is_none() && ntfyctrl::in_use() {
        notify::schedule();
        return;
    }
    if let Some(w) = ui::window::Window::current() {
        if show {
            w.present();
        }
        return;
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
