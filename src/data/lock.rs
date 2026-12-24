// SPDX-License-Identifier: GPL-3.0-only
//! The app lock's secrets (LockVault.kt, the shared Ctrl series lock):
//!
//! - A random 256-bit vault key encrypts the sign-in. It's only in memory while the app is
//!   unlocked and is wiped when it locks.
//! - It's stored encrypted with a key made from the PIN: PBKDF2 (600 000 rounds), then an HMAC
//!   with a secret kept in the keyring (the "pepper"), so the app's files alone aren't enough to
//!   guess the PIN on another computer.
//! - For fingerprint unlock (fprintd) a copy is kept in the keyring, only handed out after a match.
//! - Wrong PINs: after 5 tries a wait of 30 seconds, doubling up to 15 minutes. The count survives
//!   restarts, and the wait is measured on the boot clock, so changing the time doesn't skip it.
//! - The PIN is needed instead of the fingerprint after a restart and at least every 72 hours.
//!
//! The PIN itself is never stored.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use super::guard;
use super::keyring;

pub const PIN_MIN: usize = 6;
pub const PIN_MAX: usize = 12;
pub const SEALED_PREFIX: &str = "vault1:";
const ROUNDS: u32 = 600_000;
const MAX_TRIES: u32 = 5;
const PIN_EVERY_S: f64 = 72.0 * 3600.0;

static KEY: Mutex<Option<Vec<u8>>> = Mutex::new(None);
/// The keyring knows of a lock (see [reconcile]): the lock is on even when lock.json is gone.
static MARKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    pin_salt: String,
    pin_wrapped: String,
    pin_length: usize,
    bio: bool,
    failed: u32,
    lockout_remaining: f64,
    lockout_base: f64,
    lockout_boot: String,
    pin_at: f64,
    pin_boot: String,
}

fn path() -> PathBuf {
    super::prefs::data_dir().join("lock.json")
}

fn read() -> File {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write(f: &File) {
    super::prefs::write_json(&path(), f);
}

/// Seconds since boot, counting suspend (like Android's elapsedRealtime).
fn uptime() -> f64 {
    std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map(|s| s.trim().to_string()).unwrap_or_default()
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}
fn unb64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    SystemRandom::new().fill(&mut v).expect("random");
    v
}

fn aes_encrypt(key: &[u8], plain: &[u8]) -> Vec<u8> {
    let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).expect("key"));
    let iv = random(12);
    let mut buf = plain.to_vec();
    k.seal_in_place_append_tag(Nonce::try_assume_unique_for_key(&iv).unwrap(), Aad::empty(), &mut buf).expect("seal");
    [iv, buf].concat()
}

fn aes_decrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 + 16 {
        return None;
    }
    let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
    let mut buf = data[12..].to_vec();
    let out = k.open_in_place(Nonce::try_assume_unique_for_key(&data[..12]).ok()?, Aad::empty(), &mut buf).ok()?;
    Some(out.to_vec())
}

/// The secret mixed into every PIN check, for a new PIN: made once and kept in the keyring. None
/// when the keyring can't be read (or a new one couldn't be stored): a new one then would make the
/// PIN useless.
async fn pepper() -> Option<Vec<u8>> {
    match keyring::read("lock-pepper").await {
        Ok(Some(p)) if p.len() == 32 => return Some(p),
        Ok(None) => {}
        _ => return None,
    }
    let p = random(32);
    if !keyring::set_new("lock-pepper", "FrigateCtrl app lock", &p).await {
        return None;
    }
    // Only used once it's safely in the keyring.
    matches!(keyring::read("lock-pepper").await, Ok(Some(s)) if s == p).then_some(p)
}

async fn derive(pin: &str, salt: &[u8], pepper: Vec<u8>) -> Vec<u8> {
    let pin = pin.to_string();
    let salt = salt.to_vec();
    tokio::task::spawn_blocking(move || {
        let mut stretched = [0u8; 32];
        ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(ROUNDS).unwrap(), &salt, pin.as_bytes(), &mut stretched);
        let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &pepper);
        ring::hmac::sign(&k, &stretched).as_ref().to_vec()
    })
    .await
    .unwrap_or_default()
}

/// A PIN is set, so the app lock is on.
pub fn enabled() -> bool {
    !read().pin_wrapped.is_empty() || MARKED.load(std::sync::atomic::Ordering::SeqCst)
}

/// Writes the keyring's copy of the lock state (that a lock is set, the wrong-PIN count and wait).
/// Blocking (a keyring call): only from a worker thread.
fn save_mark_blocking(failed: u32, wait_s: f64) {
    if cfg!(test) {
        return;
    }
    if guard::mark_save(crate::app_id(), &guard::Mark { on: true, failed, wait_ms: (wait_s.max(0.0) * 1000.0) as i64 }) {
        MARKED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn save_mark(f: &File) {
    let (failed, wait) = (f.failed, f.lockout_remaining);
    let _ = tokio::task::spawn_blocking(move || save_mark_blocking(failed, wait)).await;
}

/// Call once at start (on a thread: it asks the keyring): brings lock.json and the keyring's copy
/// in line. A lock the keyring knows of stays on when lock.json was deleted (the PIN can't be
/// checked any more then: "Forgot PIN?" is the way on), and the larger wrong-PIN count and wait
/// win, so deleting the file doesn't reset the wait either. A lock set by a release before this
/// is written to the keyring here. With a keyring that doesn't answer, lock.json is what counts.
/// True when a lock was turned back on: the caller shows the lock screen.
pub fn reconcile() -> bool {
    let mut restored = false;
    let mut f = read();
    match guard::mark_load(crate::app_id()) {
        Ok(Some(m)) if m.on => {
            restored = f.pin_wrapped.is_empty();
            MARKED.store(true, std::sync::atomic::Ordering::SeqCst);
            let mut changed = false;
            if m.failed > f.failed {
                f.failed = m.failed;
                changed = true;
            }
            let wait = m.wait_ms as f64 / 1000.0;
            if wait > f.lockout_remaining.max(0.0) {
                f.lockout_remaining = wait;
                f.lockout_base = uptime();
                f.lockout_boot = boot_id();
                changed = true;
            }
            if changed {
                write(&f);
            }
        }
        Ok(_) if !f.pin_wrapped.is_empty() => save_mark_blocking(f.failed, f.lockout_remaining),
        _ => {}
    }
    restored
}

pub fn bio_enabled() -> bool {
    let f = read();
    !f.pin_wrapped.is_empty() && f.bio
}

pub fn pin_length() -> usize {
    read().pin_length
}

/// The vault key is in memory: the app is unlocked.
pub fn is_open() -> bool {
    KEY.lock().unwrap().is_some()
}

/// One repeated digit, or a straight run up or down (123456, 987654).
pub fn is_obvious(pin: &str) -> bool {
    let first = pin.chars().next();
    pin.chars().all(|c| Some(c) == first) || "01234567890123".contains(pin) || "98765432109876".contains(pin)
}

pub fn valid_pin(pin: &str) -> bool {
    (PIN_MIN..=PIN_MAX).contains(&pin.len()) && pin.chars().all(|c| c.is_ascii_digit())
}

/// False (and [f] untouched) when the keyring can't be read.
async fn store_pin(pin: &str, key: &[u8], f: &mut File) -> bool {
    let Some(pepper) = pepper().await else { return false };
    let salt = random(16);
    let kek = derive(pin, &salt, pepper).await;
    f.pin_salt = b64(&salt);
    f.pin_wrapped = b64(&aes_encrypt(&kek, key));
    f.pin_length = pin.len();
    true
}

fn mark_pin_used(f: &mut File) {
    f.pin_at = uptime();
    f.pin_boot = boot_id();
}

/// Turns the lock on with `pin`, with a new vault key. The vault is open afterwards. False (and
/// nothing changed) when the keyring can't be read.
pub async fn set_up(pin: &str) -> bool {
    let key = random(32);
    let mut f = File::default();
    if !store_pin(pin, &key, &mut f).await {
        return false;
    }
    close();
    keyring::delete("lock-bio").await;
    mark_pin_used(&mut f);
    write(&f);
    save_mark(&f).await;
    *KEY.lock().unwrap() = Some(key);
    true
}

/// A new PIN while unlocked. The vault key stays, so nothing is encrypted again.
pub async fn change_pin(pin: &str) -> bool {
    let Some(key) = KEY.lock().unwrap().clone() else { return false };
    let mut f = read();
    if !store_pin(pin, &key, &mut f).await {
        return false;
    }
    mark_pin_used(&mut f);
    write(&f);
    true
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PinResult {
    Ok,
    Wrong,
    LockedOut,
    /// The keyring can't be read: not counted as a try.
    Unavailable,
    /// The keyring answered and no longer has the key that goes with the PIN, or lock.json was
    /// deleted (see [reconcile]): no PIN can open the lock any more. Not counted either.
    KeyGone,
}

/// Checks `pin` (slow on purpose). Every try is counted before it's checked, so ending the app
/// mid-check doesn't give a free try.
pub async fn unlock_with_pin(pin: &str) -> PinResult {
    if lockout_remaining() > 0.0 {
        return PinResult::LockedOut;
    }
    let mut f = read();
    let (Some(salt), Some(wrapped)) = (unb64(&f.pin_salt), unb64(&f.pin_wrapped).filter(|w| !w.is_empty())) else { return PinResult::KeyGone };
    // (Never made here: a new one can't open anything.)
    let pepper = match keyring::read("lock-pepper").await {
        Ok(Some(p)) => p,
        Ok(None) => return PinResult::KeyGone,
        Err(()) => return PinResult::Unavailable,
    };
    f.failed += 1;
    let fails = f.failed;
    write(&f);
    let kek = derive(pin, &salt, pepper).await;
    let Some(key) = aes_decrypt(&kek, &wrapped) else {
        if fails >= MAX_TRIES {
            let steps = ((fails - MAX_TRIES) / MAX_TRIES).min(5);
            let mut f = read();
            f.lockout_remaining = (30.0 * f64::from(1u32 << steps)).min(900.0);
            f.lockout_base = uptime();
            f.lockout_boot = boot_id();
            write(&f);
        }
        save_mark(&read()).await;
        return PinResult::Wrong;
    };
    let mut f = read();
    f.failed = 0;
    mark_pin_used(&mut f);
    write(&f);
    // The keyring's copy is written on the first unlock with this version and after wrong tries.
    if fails > 1 || !MARKED.load(std::sync::atomic::Ordering::SeqCst) {
        save_mark(&f).await;
    }
    *KEY.lock().unwrap() = Some(key);
    crate::data::reset::cancel();
    PinResult::Ok
}

/// Whether the fingerprint may be used now, or the PIN is needed (after a restart or 72 hours).
pub fn pin_required() -> bool {
    let f = read();
    let now = uptime();
    f.pin_boot != boot_id() || now < f.pin_at || now - f.pin_at > PIN_EVERY_S
}

/// Turns fingerprint unlock on (after a fingerprint match). Only while unlocked.
pub async fn enable_bio() -> bool {
    let Some(key) = KEY.lock().unwrap().clone() else { return false };
    if !keyring::set("lock-bio", "FrigateCtrl fingerprint unlock", &key).await {
        return false;
    }
    let mut f = read();
    f.bio = true;
    write(&f);
    true
}

pub async fn disable_bio() {
    keyring::delete("lock-bio").await;
    let mut f = read();
    f.bio = false;
    write(&f);
}

/// Opens the vault after a fingerprint match.
pub async fn unlock_with_bio() -> bool {
    if !bio_enabled() || pin_required() || lockout_remaining() > 0.0 {
        return false;
    }
    let key = match keyring::read("lock-bio").await {
        Ok(Some(k)) => k,
        Ok(None) => {
            disable_bio().await;
            return false;
        }
        // No answer: the fingerprint stays on, the PIN is asked this time.
        Err(()) => return false,
    };
    if key.len() != 32 {
        return false;
    }
    let mut f = read();
    f.failed = 0;
    write(&f);
    *KEY.lock().unwrap() = Some(key);
    true
}

/// Wipes the vault key from memory: the app is locked.
pub fn close() {
    if let Some(mut k) = KEY.lock().unwrap().take() {
        guard::wipe(&mut k);
    }
}

/// Turns the lock off and forgets every key. Decrypt what's needed with [open] first. False: the
/// keyring didn't answer and the lock is still on (without its files it would come back at the next
/// start, with no PIN that opens it).
pub async fn disable() -> bool {
    if !clear_mark().await {
        return false;
    }
    close();
    keyring::delete("lock-bio").await;
    keyring::delete("lock-pepper").await;
    let _ = std::fs::remove_file(path());
    MARKED.store(false, std::sync::atomic::Ordering::SeqCst);
    true
}

async fn clear_mark() -> bool {
    if cfg!(test) {
        return super::keyring::delete("lock-mark").await;
    }
    tokio::task::spawn_blocking(|| guard::mark_clear(crate::app_id())).await.unwrap_or(false)
}

pub fn is_sealed(v: &str) -> bool {
    v.starts_with(SEALED_PREFIX)
}

/// Encrypts `plain` with the vault key. Only while unlocked.
pub fn seal(plain: &str) -> Option<String> {
    let key = KEY.lock().unwrap().clone()?;
    Some(format!("{SEALED_PREFIX}{}", b64(&aes_encrypt(&key, plain.as_bytes()))))
}

/// Decrypts what [seal] made, or None while locked.
pub fn open(sealed: &str) -> Option<String> {
    let key = KEY.lock().unwrap().clone()?;
    let data = unb64(sealed.strip_prefix(SEALED_PREFIX)?)?;
    String::from_utf8(aes_decrypt(&key, &data)?).ok()
}

/// Seconds of wrong-PIN wait left (0 when none).
pub fn lockout_remaining() -> f64 {
    let mut f = read();
    if f.lockout_remaining <= 0.0 {
        return 0.0;
    }
    let now = uptime();
    let rebooted = f.lockout_boot != boot_id() || now < f.lockout_base;
    let left = if rebooted { f.lockout_remaining } else { (f.lockout_remaining - (now - f.lockout_base)).max(0.0) };
    if left <= 0.0 {
        f.lockout_remaining = 0.0;
    } else {
        f.lockout_remaining = left;
        f.lockout_base = now;
        f.lockout_boot = boot_id();
    }
    write(&f);
    left
}

/// Fingerprint check through fprintd (net.reactivated.Fprint), when the phone has a reader and a
/// finger enrolled. True on a match.
pub async fn verify_fingerprint() -> bool {
    use gtk::gio;
    let Ok(conn) = gio::bus_get_future(gio::BusType::System).await else { return false };
    let Ok(dev) = conn.call_future(Some("net.reactivated.Fprint"), "/net/reactivated/Fprint/Manager", "net.reactivated.Fprint.Manager", "GetDefaultDevice", None, None, gio::DBusCallFlags::NONE, 5000).await else {
        return false;
    };
    let Some((path,)) = dev.get::<(gtk::glib::variant::ObjectPath,)>() else { return false };
    let path = path.as_str().to_string();
    let iface = "net.reactivated.Fprint.Device";
    let user = gtk::glib::user_name().to_string_lossy().to_string();
    if conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "Claim", Some(&(user,).into()), None, gio::DBusCallFlags::NONE, 5000).await.is_err() {
        return false;
    }
    let (tx, rx) = async_channel::bounded::<bool>(1);
    #[allow(deprecated)]
    let sub = conn.signal_subscribe(Some("net.reactivated.Fprint"), Some(iface), Some("VerifyStatus"), Some(&path), None, gio::DBusSignalFlags::NONE, move |_, _, _, _, _, params| {
        if let Some((result, done)) = params.get::<(String, bool)>() {
            if done || result == "verify-match" {
                let _ = tx.try_send(result == "verify-match");
            }
        }
    });
    let started = conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "VerifyStart", Some(&("any",).into()), None, gio::DBusCallFlags::NONE, 5000).await.is_ok();
    let ok = if started {
        match futures_util::future::select(Box::pin(rx.recv()), Box::pin(gtk::glib::timeout_future_seconds(30))).await {
            futures_util::future::Either::Left((r, _)) => r.unwrap_or(false),
            futures_util::future::Either::Right(_) => false,
        }
    } else {
        false
    };
    #[allow(deprecated)]
    conn.signal_unsubscribe(sub);
    let _ = conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "VerifyStop", None, None, gio::DBusCallFlags::NONE, 5000).await;
    let _ = conn.call_future(Some("net.reactivated.Fprint"), &path, iface, "Release", None, None, gio::DBusCallFlags::NONE, 5000).await;
    ok
}

/// Whether the phone has a fingerprint enrolled for this user (fprintd).
pub async fn fingerprint_available() -> bool {
    use gtk::gio;
    let Ok(conn) = gio::bus_get_future(gio::BusType::System).await else { return false };
    let Ok(dev) = conn.call_future(Some("net.reactivated.Fprint"), "/net/reactivated/Fprint/Manager", "net.reactivated.Fprint.Manager", "GetDefaultDevice", None, None, gio::DBusCallFlags::NONE, 3000).await else {
        return false;
    };
    let Some((path,)) = dev.get::<(gtk::glib::variant::ObjectPath,)>() else { return false };
    let user = gtk::glib::user_name().to_string_lossy().to_string();
    match conn.call_future(Some("net.reactivated.Fprint"), path.as_str(), "net.reactivated.Fprint.Device", "ListEnrolledFingers", Some(&(user,).into()), None, gio::DBusCallFlags::NONE, 3000).await {
        Ok(v) => v.get::<(Vec<String>,)>().map(|(l,)| !l.is_empty()).unwrap_or(false),
        Err(_) => false,
    }
}

/// "Forgot PIN?": the phone's owner confirms with their own password through polkit (Phosh shows
/// its password prompt). Some(true) confirmed, Some(false) refused or cancelled, None when the
/// phone has no polkit to ask with.
pub async fn confirm_owner() -> Option<bool> {
    // Test builds: CTRL_TEST_PHONE_PASSWORD=ok|no answers instead of the prompt (as in guard.rs).
    #[cfg(feature = "testhooks")]
    if let Ok(v) = std::env::var("CTRL_TEST_PHONE_PASSWORD") {
        return Some(v == "ok");
    }
    use gtk::gio;
    use gtk::glib::Variant;
    use gtk::prelude::ToVariant;
    let conn = gio::bus_get_future(gio::BusType::System).await.ok()?;
    let pid = std::process::id();
    let start: u64 = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit(')').next().and_then(|r| r.split_whitespace().nth(19)).and_then(|x| x.parse().ok())).unwrap_or(0);
    let uid = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|x| x.parse::<i32>().ok())).unwrap_or(-1);
    let details: std::collections::HashMap<String, Variant> = [("pid".to_string(), pid.to_variant()), ("start-time".to_string(), start.to_variant()), ("uid".to_string(), uid.to_variant())].into_iter().collect();
    let subject = ("unix-process".to_string(), details);
    let empty: std::collections::HashMap<String, String> = Default::default();
    let args = (subject, "org.freedesktop.policykit.exec".to_string(), empty, 1u32, String::new()).to_variant();
    let r = conn.call_future(Some("org.freedesktop.PolicyKit1"), "/org/freedesktop/PolicyKit1/Authority", "org.freedesktop.PolicyKit1.Authority", "CheckAuthorization", Some(&args), None, gio::DBusCallFlags::NONE, 120_000).await;
    match r {
        Ok(v) => Some(v.child_value(0).child_value(0).get::<bool>().unwrap_or(false)),
        Err(e) if e.to_string().contains("ServiceUnknown") => None,
        Err(_) => Some(false),
    }
}
