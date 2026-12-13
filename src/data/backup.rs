// SPDX-License-Identifier: GPL-3.0-only
//! FrigateCtrl's own settings as a small JSON file, to move them to another phone or keep a copy
//! (SettingsBackup.kt, the same format as on Android, so files move between the two).
//!
//! Never in the file: the server address, the login, the app PIN, anything about the app lock, a
//! confirmed certificate, the "plain HTTP accepted" choice and the push address. Reading a file can
//! switch "Hide in screenshots" and "Hide in recent apps" on but never off, never touches the app
//! lock, never turns notifications or push on or off, never trusts a certificate or allows HTTP.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use super::prefs::Prefs;

pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Int(i64),
    Bool(bool),
    Set(BTreeSet<String>),
}

/// The keys in the order the confirmation lists them, with their label.
pub const KEYS: [(&str, &str); 19] = [
    ("grid_columns", "Grid columns"),
    ("thumb_refresh_seconds", "Thumbnail refresh"),
    ("show_disabled_cameras", "Show disabled cameras"),
    ("prefer_sub_stream", "Prefer sub stream"),
    ("start_muted", "Start muted"),
    ("auto_picture_in_picture", "Picture-in-picture"),
    ("keep_screen_on", "Keep screen on"),
    ("timeline_minutes", "Timeline span when opened"),
    ("event_preroll_seconds", "Start events early by"),
    ("timeline_haptics", "Haptic ticks"),
    ("notify_detections", "Notify about"),
    ("notify_interval_minutes", "Background check"),
    ("quiet_hours", "Quiet hours"),
    ("quiet_from", "From"),
    ("quiet_to", "Until"),
    ("muted_cameras", "Cameras that don't notify"),
    ("muted_labels", "Objects that don't notify"),
    ("hide_in_screenshots", "Hide in screenshots"),
    ("hide_in_recent_apps", "Hide in recent apps"),
];

fn int_choices(key: &str) -> Option<Vec<i64>> {
    Some(match key {
        "grid_columns" => vec![0, 1, 2, 3],
        "thumb_refresh_seconds" => vec![0, 2, 4, 10],
        "timeline_minutes" => vec![5, 15, 60, 360],
        "event_preroll_seconds" => vec![0, 3, 5, 10],
        "notify_interval_minutes" => vec![15, 30, 60, 120, 360],
        "quiet_from" | "quiet_to" => (0..24).collect(),
        _ => return None,
    })
}

fn is_set(key: &str) -> bool {
    key == "muted_cameras" || key == "muted_labels"
}

fn only_on(key: &str) -> bool {
    key == "hide_in_screenshots" || key == "hide_in_recent_apps"
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || " _-".contains(c))
}

/// The settings as they are now.
pub fn current(p: &Prefs) -> Vec<(&'static str, V)> {
    vec![
        ("grid_columns", V::Int(p.grid_columns.min(3) as i64)),
        ("thumb_refresh_seconds", V::Int(p.thumb_refresh as i64)),
        ("show_disabled_cameras", V::Bool(p.show_disabled)),
        ("prefer_sub_stream", V::Bool(p.prefer_sub)),
        ("start_muted", V::Bool(p.start_muted)),
        ("auto_picture_in_picture", V::Bool(p.auto_pip)),
        ("keep_screen_on", V::Bool(p.keep_awake)),
        ("timeline_minutes", V::Int(p.timeline_minutes as i64)),
        ("event_preroll_seconds", V::Int(p.event_preroll as i64)),
        ("timeline_haptics", V::Bool(p.timeline_haptics)),
        ("notify_detections", V::Bool(p.notify_detections)),
        ("notify_interval_minutes", V::Int(p.notify_interval as i64)),
        ("quiet_hours", V::Bool(p.quiet_hours)),
        ("quiet_from", V::Int(p.quiet_from as i64)),
        ("quiet_to", V::Int(p.quiet_to as i64)),
        ("muted_cameras", V::Set(p.muted_cameras.clone())),
        ("muted_labels", V::Set(p.muted_labels.clone())),
        ("hide_in_screenshots", V::Bool(p.hide_screenshots)),
        ("hide_in_recent_apps", V::Bool(p.hide_recents)),
    ]
}

pub fn to_json(p: &Prefs) -> String {
    let mut s = Map::new();
    for (k, v) in current(p) {
        s.insert(
            k.to_string(),
            match v {
                V::Int(i) => json!(i),
                V::Bool(b) => json!(b),
                V::Set(set) => json!(set.into_iter().collect::<Vec<_>>()),
            },
        );
    }
    serde_json::to_string_pretty(&json!({"app": "FrigateCtrl", "kind": "settings", "version": 1, "settings": Value::Object(s)})).unwrap_or_default()
}

/// Reads a settings file; None when it isn't a FrigateCtrl settings file. Odd values are skipped.
pub fn parse(text: &str) -> Option<Vec<(&'static str, V)>> {
    let root: Value = serde_json::from_str(text).ok()?;
    if root.get("app")?.as_str()? != "FrigateCtrl" || root.get("kind")?.as_str()? != "settings" {
        return None;
    }
    let version = root.get("version")?.as_i64()?;
    if !(1..=1).contains(&version) {
        return None;
    }
    let s = root.get("settings")?.as_object()?;
    let mut out = vec![];
    for (key, _) in KEYS {
        let Some(raw) = s.get(key).filter(|v| !v.is_null()) else { continue };
        if let Some(choices) = int_choices(key) {
            if let Some(i) = raw.as_i64().filter(|i| choices.contains(i)) {
                out.push((key, V::Int(i)));
            }
        } else if is_set(key) {
            if let Some(a) = raw.as_array() {
                out.push((key, V::Set(a.iter().take(500).filter_map(|x| x.as_str()).filter(|x| name_ok(x)).map(str::to_string).collect())));
            }
        } else if let Some(b) = raw.as_bool() {
            out.push((key, V::Bool(b)));
        }
    }
    Some(out)
}

/// The keys whose value in `incoming` would replace a different one now.
pub fn changes(p: &Prefs, incoming: &[(&'static str, V)]) -> Vec<(&'static str, V, V)> {
    let now = current(p);
    incoming
        .iter()
        .filter_map(|(k, new)| {
            let old = now.iter().find(|(c, _)| c == k).map(|x| x.1.clone())?;
            let differs = if only_on(k) { *new == V::Bool(true) && old != V::Bool(true) } else { *new != old };
            differs.then(|| (*k, old, new.clone()))
        })
        .collect()
}

/// Applies exactly the changes the confirmation listed.
pub fn apply(p: &mut Prefs, changes: &[(&'static str, V, V)]) {
    for (k, _, v) in changes {
        match (*k, v) {
            ("grid_columns", V::Int(i)) => p.grid_columns = *i as u32,
            ("thumb_refresh_seconds", V::Int(i)) => p.thumb_refresh = *i as u32,
            ("show_disabled_cameras", V::Bool(b)) => p.show_disabled = *b,
            ("prefer_sub_stream", V::Bool(b)) => p.prefer_sub = *b,
            ("start_muted", V::Bool(b)) => p.start_muted = *b,
            ("auto_picture_in_picture", V::Bool(b)) => p.auto_pip = *b,
            ("keep_screen_on", V::Bool(b)) => p.keep_awake = *b,
            ("timeline_minutes", V::Int(i)) => p.timeline_minutes = *i as u32,
            ("event_preroll_seconds", V::Int(i)) => p.event_preroll = *i as u32,
            ("timeline_haptics", V::Bool(b)) => p.timeline_haptics = *b,
            ("notify_detections", V::Bool(b)) => p.notify_detections = *b,
            ("notify_interval_minutes", V::Int(i)) => p.notify_interval = *i as u32,
            ("quiet_hours", V::Bool(b)) => p.quiet_hours = *b,
            ("quiet_from", V::Int(i)) => p.quiet_from = *i as u32,
            ("quiet_to", V::Int(i)) => p.quiet_to = *i as u32,
            ("muted_cameras", V::Set(s)) => p.muted_cameras = s.clone(),
            ("muted_labels", V::Set(s)) => p.muted_labels = s.clone(),
            // Only ever switched on by a file.
            ("hide_in_screenshots", _) => p.hide_screenshots = true,
            ("hide_in_recent_apps", _) => p.hide_recents = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_rules() {
        let mut p = Prefs::default();
        p.grid_columns = 2;
        p.muted_cameras.insert("front".into());
        p.hide_screenshots = true;
        let text = to_json(&p);
        let parsed = parse(&text).unwrap();
        let base = Prefs::default();
        let ch = changes(&base, &parsed);
        assert!(ch.iter().any(|c| c.0 == "grid_columns"));
        // A file never turns a hide switch off.
        let off = parse(&to_json(&Prefs::default())).unwrap();
        assert!(changes(&p, &off).iter().all(|c| c.0 != "hide_in_screenshots"));
        assert!(parse("{\"app\":\"Other\"}").is_none());
    }
}
