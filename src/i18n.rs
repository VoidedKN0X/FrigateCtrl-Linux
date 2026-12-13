// SPDX-License-Identifier: GPL-3.0-only
//! Translations: English, Dutch, French and German, following the phone's language
//! (as on Android). The tables come from the Android app's strings, compiled in.

use std::collections::HashMap;
use std::sync::OnceLock;

static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

fn language() -> &'static str {
    for name in gtk::glib::language_names() {
        let n = name.as_str();
        for l in ["nl", "fr", "de"] {
            if n == l || n.starts_with(&format!("{l}_")) {
                return l;
            }
        }
        if n.starts_with("en") || n == "C" {
            return "en";
        }
    }
    "en"
}

fn table() -> &'static HashMap<&'static str, &'static str> {
    TABLE.get_or_init(|| {
        let src = match language() {
            "nl" => include_str!("../data/i18n/nl.json"),
            "fr" => include_str!("../data/i18n/fr.json"),
            "de" => include_str!("../data/i18n/de.json"),
            _ => "{}",
        };
        let map: HashMap<String, String> = serde_json::from_str(src).unwrap_or_default();
        map.into_iter().map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str()))).collect()
    })
}

/// The text in the phone's language.
pub fn t(s: &'static str) -> &'static str {
    table().get(s).copied().unwrap_or(s)
}

/// A translated sentence with values: `{name}` placeholders, filled by name.
pub fn f(template: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = t(template).to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

/// One of two sentences by count (Android plurals): `one` for a single thing ("1 request"; French
/// also uses it for 0), `other` for the rest. Both may use `{name}` placeholders like [f].
pub fn pf(count: i64, one: &'static str, other: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let single = match language() {
        "fr" => count == 0 || count == 1,
        _ => count == 1,
    };
    f(if single { one } else { other }, args)
}

/// The phone's language code ("en", "nl", "fr" or "de").
pub fn lang() -> &'static str {
    language()
}

/// Strings shown through tables (lock-again times, backup keys, camera switches, time ranges), listed
/// here so scripts/i18n.py finds them for the translation tables.
#[allow(dead_code)]
fn table_strings() -> Vec<&'static str> {
    vec![
        t("As soon as you leave the app"),
        t("After 1 minute away"),
        t("After 5 minutes away"),
        t("After 15 minutes away"),
        t("After 1 hour away"),
        t("Only when the app restarts"),
        t("Grid columns"),
        t("Thumbnail refresh"),
        t("Show disabled cameras"),
        t("Prefer sub stream"),
        t("Start muted"),
        t("Picture-in-picture"),
        t("Keep screen on"),
        t("Timeline span when opened"),
        t("Start events early by"),
        t("Haptic ticks"),
        t("Notify about"),
        t("Background check"),
        t("Quiet hours"),
        t("From"),
        t("Until"),
        t("Cameras that don't notify"),
        t("Objects that don't notify"),
        t("Hide in screenshots"),
        t("Hide in recent apps"),
        t("Camera"),
        t("Turn the whole camera on or off in Frigate"),
        t("Object detection"),
        t("Look for people, cars and other objects"),
        t("Recording"),
        t("Save recordings to disk"),
        t("Snapshots"),
        t("Save a picture of each detected object"),
        t("Audio detection"),
        t("Listen for sounds like barking or alarms"),
        t("Notifications"),
        t("Frigate's own push notifications"),
        t("24 hours"),
        t("7 days"),
        t("30 days"),
        t("All time"),
        t("Last hour"),
        t("Last 6 hours"),
        t("Last 24 hours"),
        t("Last 3 days"),
    ]
}
