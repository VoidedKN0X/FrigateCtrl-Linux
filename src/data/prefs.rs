// SPDX-License-Identifier: GPL-3.0-only
//! The app's own settings (Settings.kt, LockSettings.kt, NotifySettings.kt): a JSON file in
//! ~/.config/frigatectrl. The server and login are in session.rs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    // Appearance
    /// "system", "light", "dark" or "black".
    pub theme: String,
    /// "Colour from wallpaper" (on by default since Ctrl Island): the tones come from the phone's
    /// accent colour instead of FrigateCtrl's pink. A new key, so the old switch (off by default
    /// before) doesn't carry over, as on Android.
    pub wallpaper_colour: bool,
    /// A solid tab bar instead of a see-through one.
    pub reduce_transparency: bool,
    // Cameras
    /// 0 = automatic, otherwise a fixed number of columns (1-3).
    pub grid_columns: u32,
    /// Seconds between thumbnail refreshes; 0 = never.
    pub thumb_refresh: u32,
    pub show_disabled: bool,
    // Live
    pub prefer_sub: bool,
    pub start_muted: bool,
    pub keep_awake: bool,
    pub auto_pip: bool,
    // History
    /// Minutes visible on the timeline when History opens.
    pub timeline_minutes: u32,
    pub timeline_haptics: bool,
    /// Seconds before an event's start that playback begins when jumping to it.
    pub event_preroll: u32,
    // App lock (the PIN itself is in lock.rs)
    /// Seconds away before the lock asks again: 0 immediately, -1 only on restart.
    pub lock_after: i64,
    pub hide_screenshots: bool,
    pub hide_recents: bool,
    /// "Alerts while locked": the login stays readable by the background check while locked.
    pub alerts_while_locked: bool,
    // Notifications
    pub notify_enabled: bool,
    /// "Run in the background": FrigateCtrl keeps checking after its window closes and starts at
    /// login (NtfyCtrl may wake it). Off: alerts only while it's open.
    pub run_in_background: bool,
    pub notify_push: bool,
    pub notify_detections: bool,
    pub notify_interval: u32,
    pub muted_cameras: BTreeSet<String>,
    pub muted_labels: BTreeSet<String>,
    pub quiet_hours: bool,
    pub quiet_from: u32,
    pub quiet_to: u32,
    /// Cameras snoozed from a notification, with when each snooze ends (seconds since 1970).
    pub snoozed: BTreeMap<String, i64>,
    /// The ntfy server the push address lives on.
    pub push_server: String,
    /// The push address (an unguessable topic on the ntfy server).
    pub push_endpoint: Option<String>,
    /// When the last push arrived (seconds since 1970, 0 = never).
    pub push_last: i64,
    /// The camera last opened.
    pub last_camera: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            wallpaper_colour: true,
            reduce_transparency: false,
            grid_columns: 0,
            thumb_refresh: 4,
            show_disabled: true,
            prefer_sub: false,
            start_muted: true,
            keep_awake: true,
            auto_pip: true,
            timeline_minutes: 15,
            timeline_haptics: true,
            event_preroll: 3,
            lock_after: 0,
            hide_screenshots: false,
            hide_recents: false,
            alerts_while_locked: false,
            notify_enabled: false,
            run_in_background: true,
            notify_push: false,
            notify_detections: false,
            notify_interval: 15,
            muted_cameras: BTreeSet::new(),
            muted_labels: BTreeSet::new(),
            quiet_hours: false,
            quiet_from: 23,
            quiet_to: 7,
            snoozed: BTreeMap::new(),
            push_server: "https://ntfy.sh".into(),
            push_endpoint: None,
            push_last: 0,
            last_camera: String::new(),
        }
    }
}

/// Lock again: seconds away (-1 = only when the app restarts), with its label.
pub const LOCK_AGAIN: [(i64, &str); 6] = [
    (0, "As soon as you leave the app"),
    (60, "After 1 minute away"),
    (300, "After 5 minutes away"),
    (900, "After 15 minutes away"),
    (3600, "After 1 hour away"),
    (-1, "Only when the app restarts"),
];

/// How long "Snooze 1 h" on a notification snoozes a camera.
pub const SNOOZE_S: i64 = 3600;

pub fn now_s() -> i64 {
    gtk::glib::real_time() / 1_000_000
}

impl Prefs {
    /// Seconds away before the lock asks again (-1: only on restart).
    pub fn lock_after(&self) -> i64 {
        self.lock_after
    }

    /// Whether quiet hours are on and the current hour is inside them (the range may run past midnight).
    pub fn in_quiet_hours(&self) -> bool {
        if !self.quiet_hours || self.quiet_from == self.quiet_to {
            return false;
        }
        let h = gtk::glib::DateTime::now_local().map(|d| d.hour() as u32).unwrap_or(12);
        if self.quiet_from < self.quiet_to { h >= self.quiet_from && h < self.quiet_to } else { h >= self.quiet_from || h < self.quiet_to }
    }

    pub fn is_snoozed(&self, camera: &str) -> bool {
        self.snoozed.get(camera).map(|u| *u > now_s()).unwrap_or(false)
    }

    /// Snoozes that are still running.
    pub fn active_snoozes(&self) -> Vec<(String, i64)> {
        let now = now_s();
        self.snoozed.iter().filter(|(_, u)| **u > now).map(|(c, u)| (c.clone(), *u)).collect()
    }
}

/// Camera names from the server are only stored when they look like one (Snooze.kt).
pub fn camera_name_ok(c: &str) -> bool {
    !c.is_empty() && c.len() <= 64 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// Unit tests keep their files in a folder of their own.
#[cfg(test)]
pub fn config_dir() -> PathBuf {
    std::env::temp_dir().join(format!("frigatectrl-test-{}", std::process::id()))
}
#[cfg(test)]
pub fn data_dir() -> PathBuf {
    config_dir()
}

#[cfg(not(test))]
pub fn config_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("frigatectrl")
}

#[cfg(not(test))]
pub fn data_dir() -> PathBuf {
    gtk::glib::user_data_dir().join("frigatectrl")
}

pub fn cache_dir() -> PathBuf {
    gtk::glib::user_cache_dir().join("frigatectrl")
}

fn path() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn load() -> Prefs {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(p: &Prefs) {
    write_json(&path(), p);
    set_autostart(p.notify_enabled && p.run_in_background && crate::data::session::configured() && !crate::ntfyctrl::in_use());
}

pub fn update(f: impl FnOnce(&mut Prefs)) -> Prefs {
    let mut p = load();
    f(&mut p);
    save(&p);
    p
}

/// Logging out: settings stay, but notifications go off and everything about the server goes.
pub fn reset_for_logout() {
    update(|p| {
        p.notify_enabled = false;
        p.notify_push = false;
        p.push_endpoint = None;
        p.push_last = 0;
        p.snoozed.clear();
        p.muted_cameras.clear();
        p.muted_labels.clear();
        p.alerts_while_locked = false;
        p.last_camera.clear();
    });
}

/// Writes atomically (a temporary file, then a rename), private to this user.
pub fn write_json<T: Serialize>(path: &std::path::Path, v: &T) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(j) = serde_json::to_vec_pretty(v) {
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, j).is_ok() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// Starts FrigateCtrl hidden at login, so background checks and instant alerts run
/// (Android's WorkManager job).
pub fn set_autostart(on: bool) {
    let dir = gtk::glib::user_config_dir().join("autostart");
    let file = dir.join("com.vknxworks.FrigateCtrl.Background.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = installed_exe("frigatectrl");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        file,
        format!("[Desktop Entry]\nType=Application\nName=FrigateCtrl (alerts)\nComment=Checks your Frigate server for new alerts\nExec={exe} --background\nIcon=com.vknxworks.FrigateCtrl\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"),
    );
}

/// The path to start this app by (autostart entry): the running binary's, without the " (deleted)"
/// Linux adds to /proc/self/exe while an update replaces the file; if that file is gone, the
/// installed one in ~/.local/bin, or just the program's name.
fn installed_exe(name: &str) -> String {
    let exe = std::env::current_exe().ok().map(|p| p.display().to_string()).unwrap_or_default();
    let exe = exe.trim_end_matches(" (deleted)").to_string();
    let local = gtk::glib::home_dir().join(".local/bin").join(name);
    if !exe.is_empty() && std::path::Path::new(&exe).is_file() {
        exe
    } else if local.is_file() {
        local.display().to_string()
    } else {
        name.to_string()
    }
}
