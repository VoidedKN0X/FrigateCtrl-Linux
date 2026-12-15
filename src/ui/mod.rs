// SPDX-License-Identifier: GPL-3.0-only
pub mod camera;
pub mod cameras;
pub mod explore;
pub mod exports;
pub mod health;
pub mod history;
pub mod home;
pub mod img;
pub mod lock;
pub mod motion;
pub mod notifications;
pub mod ratio;
#[cfg(feature = "testhooks")]
pub mod frametest;
/// Test builds: frametest.rs reports the bar's blur; this app has none (as on Android).
#[cfg(feature = "testhooks")]
pub mod blurbar {
    pub fn enabled() -> bool {
        false
    }
    pub fn radius() -> f32 {
        0.0
    }
}
pub mod release;
pub mod settings;
pub mod setup;
#[cfg(feature = "testhooks")]
pub mod soak;
pub mod timeline;
pub mod util;
pub mod wall;
pub mod window;
pub mod you;

/// For checking screens on a device: FRIGATECTRL_PAGE=you|settings|notifications|camera:<name>|…
pub fn debug_page(w: &window::Window, p: &str) {
    match p {
        "you" => w.push(&you::page(w)),
        "settings" => w.push(&settings::page(w)),
        "notifications" => w.push(&notifications::page(w)),
        "setup" => w.show_setup(true),
        "pin:enable" => lock::request(w, lock::PinRequest::Enable, |_| {}),
        "lock" => lock::show(w),
        other if other.starts_with("motion:") => w.push(&motion::page(w, &other[7..], std::rc::Rc::new(|_| {}))),
        other if other.starts_with("history:") => {
            let cam = &other[8..];
            w.open_route(&format!("review:{cam}:{}", util::now_f() - 3600.0));
        }
        other => w.open_route(other),
    }
}
