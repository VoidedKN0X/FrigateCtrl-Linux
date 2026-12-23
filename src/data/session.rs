// SPDX-License-Identifier: GPL-3.0-only
//! The saved server and login (Prefs.kt). The address, username, a trusted certificate and the
//! "http is fine" choice are in ~/.config/frigatectrl/server.json; the password and Frigate's token
//! are in the keyring. With the app lock on (and "Alerts while locked" off) they're also sealed with
//! the lock's key, so they can't be read while the app is locked.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use super::{keyring, lock, prefs};
use crate::api;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub base_url: String,
    pub username: String,
    /// "Allow self-signed certificate": a certificate is (or should be) pinned.
    pub allow_insecure: bool,
    /// SHA-256 (hex) of the self-signed certificate the person confirmed; "" when none.
    pub pinned_cert: String,
    /// The person confirmed their http:// address is unencrypted.
    pub http_ack: bool,
}

impl Server {
    pub fn is_http(&self) -> bool {
        self.base_url.to_lowercase().starts_with("http://")
    }
    pub fn host(&self) -> String {
        self.base_url.split_once("://").map(|x| x.1).unwrap_or(&self.base_url).trim_end_matches('/').to_string()
    }
}

fn path() -> std::path::PathBuf {
    prefs::config_dir().join("server.json")
}

pub fn server() -> Server {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_server(s: &Server) {
    prefs::write_json(&path(), s);
}

static SEALED: AtomicBool = AtomicBool::new(false);

/// A server is saved.
pub fn configured() -> bool {
    !server().base_url.is_empty()
}

/// The login is sealed with the app lock (and so unreadable while it's locked).
pub fn sealed() -> bool {
    SEALED.load(Ordering::SeqCst)
}

/// The login should be sealed: the lock is on and "Alerts while locked" is off.
pub fn seal_wanted() -> bool {
    lock::enabled() && !prefs::load().alerts_while_locked
}

/// The background check can't read the login right now (sealed, and the app is locked).
pub fn login_sealed_away() -> bool {
    sealed() && !lock::is_open()
}

async fn read(kind: &str) -> String {
    let raw = keyring::get(kind).await.and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
    if lock::is_sealed(&raw) {
        SEALED.store(true, Ordering::SeqCst);
        lock::open(&raw).unwrap_or_default()
    } else {
        raw
    }
}

/// Reads the saved state into the client (at start, and after unlocking).
pub async fn load() {
    SEALED.store(false, Ordering::SeqCst);
    let s = server();
    let password = read("password").await;
    let token = read("token").await;
    api::api().reload(&s.base_url, &s.username, &password, &token, if s.allow_insecure { &s.pinned_cert } else { "" }, s.http_ack);
}

async fn store(kind: &str, label: &str, v: &str) {
    if v.is_empty() {
        keyring::delete(kind).await;
        return;
    }
    let stored = if seal_wanted() {
        match lock::seal(v) {
            Some(s) => s,
            // Locked: nothing is saved then (the old value stays).
            None => return,
        }
    } else {
        v.to_string()
    };
    if lock::is_sealed(&stored) {
        SEALED.store(true, Ordering::SeqCst);
    }
    keyring::set(kind, label, stored.as_bytes()).await;
}

/// Saves a renewed token.
pub async fn save_token(v: String) {
    store("token", "FrigateCtrl login token", &v).await;
}

/// Seals or unseals the saved login to match [seal_wanted] (needs the app unlocked if sealed now).
pub async fn reseal() {
    let password = read("password").await;
    let token = read("token").await;
    SEALED.store(false, Ordering::SeqCst);
    store("password", "FrigateCtrl password", &password).await;
    store("token", "FrigateCtrl login token", &token).await;
}

/// Turning the app lock off (while unlocked): the lock's key goes, then the login is saved without
/// it. "Alerts while locked" starts from the most secure again the next time the lock is turned on.
pub async fn disable_lock() {
    let password = read("password").await;
    let token = read("token").await;
    lock::disable().await;
    prefs::update(|p| p.alerts_while_locked = false);
    SEALED.store(false, Ordering::SeqCst);
    store("password", "FrigateCtrl password", &password).await;
    store("token", "FrigateCtrl login token", &token).await;
}

/// "Alerts while locked" changed (while unlocked): the login is sealed or unsealed to match.
pub async fn set_alerts_while_locked(on: bool) {
    let password = read("password").await;
    let token = read("token").await;
    prefs::update(|p| p.alerts_while_locked = on);
    SEALED.store(false, Ordering::SeqCst);
    store("password", "FrigateCtrl password", &password).await;
    store("token", "FrigateCtrl login token", &token).await;
}

/// Saves the server the setup screen just logged in to.
pub async fn save_login(base: &str, username: &str, password: &str, token: &str, pin: &str, insecure: bool) {
    let s = Server { base_url: base.to_string(), username: username.to_string(), allow_insecure: insecure && !pin.is_empty(), pinned_cert: if insecure { pin.to_string() } else { String::new() }, http_ack: base.to_lowercase().starts_with("http://") };
    save_server(&s);
    SEALED.store(false, Ordering::SeqCst);
    store("password", "FrigateCtrl password", password).await;
    store("token", "FrigateCtrl login token", token).await;
    api::api().reload(&s.base_url, username, password, token, if s.allow_insecure { pin } else { "" }, s.http_ack);
}

/// The saved password, for the setup screen (only reused for the same server and username).
pub async fn saved_password() -> String {
    read("password").await
}

/// Trusts `fingerprint` for the saved server from now on.
pub fn pin_saved_server(fingerprint: &str) {
    let mut s = server();
    s.pinned_cert = fingerprint.to_string();
    s.allow_insecure = true;
    save_server(&s);
    api::api().set_pin(fingerprint);
}

pub fn acknowledge_http() {
    let mut s = server();
    s.http_ack = true;
    save_server(&s);
    api::api().set_http_ok();
}

/// Log out: the server, the login and everything kept from it go.
pub async fn forget() -> bool {
    keyring::delete("password").await;
    keyring::delete("token").await;
    let _ = std::fs::remove_file(path());
    SEALED.store(false, Ordering::SeqCst);
    api::api().clear();
    !path().exists()
}

/// The display name for a camera or label from the server: "front_door" → "Front door".
pub fn pretty(name: &str) -> String {
    let s: String = name.replace('_', " ").chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s: String = s.chars().take(60).collect();
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}
