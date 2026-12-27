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
    /// A random number of this login, new with each: what refused.rs knows it by (the password is only in the keyring).
    pub login_id: String,
}

impl Server {
    /// (Logins from before 1.0.25 have no number.)
    pub fn mark(&self) -> String {
        format!("login {}", self.login_id)
    }
    pub fn is_http(&self) -> bool {
        self.base_url.to_lowercase().starts_with("http://")
    }
    pub fn host(&self) -> String {
        self.base_url.split_once("://").map(|x| x.1).unwrap_or(&self.base_url).trim_end_matches('/').to_string()
    }
}

pub fn path() -> std::path::PathBuf {
    prefs::config_dir().join("server.json")
}

pub fn server() -> Server {
    crate::intact::load(&path())
}

/// False: it couldn't be saved.
pub fn save_server(s: &Server) -> bool {
    prefs::write_json(&path(), s)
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

const PASSWORD: (&str, &str) = ("password", "FrigateCtrl password");
const TOKEN: (&str, &str) = ("token", "FrigateCtrl login token");

/// One change or read of the saved login at a time (the start, an alert, a retry, the screens).
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// The keyring said what the saved login is (or that there is none).
static KNOWN: AtomicBool = AtomicBool::new(false);
/// Logged in this run, but the keyring didn't take it yet: what is in the client counts.
static UNSAVED: AtomicBool = AtomicBool::new(false);

/// The keyring hasn't said yet what the saved login is. Nobody is logged out then: it is read
/// again ([load]) until it answers.
pub fn silent() -> bool {
    configured() && !KNOWN.load(Ordering::SeqCst)
}

/// The saved login (or a half of it) is there, but the lock's key doesn't open it: only a new one helps.
static DAMAGED: AtomicBool = AtomicBool::new(false);

pub fn damaged() -> bool {
    DAMAGED.load(Ordering::SeqCst)
}

/// Exists while what the keyring has is not this server's login: a log-out or a new login the
/// keyring didn't take yet. It is never read then.
fn stale() -> std::path::PathBuf {
    prefs::config_dir().join("login-stale")
}

/// Why a saved login isn't known. Never the same as "there is none".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unread {
    /// The keyring didn't answer.
    Keyring,
    /// It's sealed and this lock's key doesn't open it (or the app is locked).
    Sealed,
}

/// What the keyring has under `kind` ("" when it has none), and whether it's sealed there.
async fn read(kind: (&str, &str)) -> Result<(String, bool), Unread> {
    let raw = keyring::read(kind.0).await.map_err(|_| Unread::Keyring)?;
    let raw = raw.and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
    if lock::is_sealed(&raw) { Ok((lock::open(&raw).ok_or(Unread::Sealed)?, true)) } else { Ok((raw, false)) }
}

/// False: not saved (the keyring didn't answer, or it has to be sealed and the app is locked); what
/// was there stays.
async fn store(kind: (&str, &str), v: &str, seal: bool) -> bool {
    if v.is_empty() {
        return keyring::delete(kind.0).await;
    }
    let stored = if seal {
        let Some(s) = lock::seal(v) else { return false };
        s
    } else {
        v.to_string()
    };
    keyring::set(kind.0, kind.1, stored.as_bytes()).await
}

async fn store_both(password: &str, token: &str) -> bool {
    let seal = seal_wanted();
    let ok = store(PASSWORD, password, seal).await && store(TOKEN, token, seal).await;
    if ok {
        SEALED.store(seal && !(password.is_empty() && token.is_empty()), Ordering::SeqCst);
        UNSAVED.store(false, Ordering::SeqCst);
        let _ = std::fs::remove_file(stale());
    }
    ok
}

/// Reads the saved state into the client (at start, after unlocking, and again after the keyring
/// didn't answer). False: the keyring didn't answer; what the client has stays as it is.
pub async fn load() -> bool {
    let _one = ONE.lock().await;
    let s = server();
    let into_client = |password: &str, token: &str| api::api().reload(&s.base_url, &s.username, password, token, if s.allow_insecure { &s.pinned_cert } else { "" }, s.http_ack);
    if stale().exists() {
        if UNSAVED.load(Ordering::SeqCst) {
            let (password, token) = api::api().login();
            return store_both(&password, &token).await;
        }
        // Another login's, or one that was logged out: it only still has to go.
        if !KNOWN.load(Ordering::SeqCst) {
            into_client("", "");
        }
        KNOWN.store(true, Ordering::SeqCst);
        SEALED.store(false, Ordering::SeqCst);
        return store_both("", "").await;
    }
    let (at, was_open) = (lock::locks(), lock::is_open());
    let password = read(PASSWORD).await;
    let token = if password == Err(Unread::Keyring) { password.clone() } else { read(TOKEN).await };
    if token == Err(Unread::Keyring) {
        if !KNOWN.load(Ordering::SeqCst) {
            into_client("", "");
        }
        return false;
    }
    SEALED.store([&password, &token].iter().any(|r| !matches!(r, Ok((_, false)))), Ordering::SeqCst);
    KNOWN.store(true, Ordering::SeqCst);
    // (Locked meanwhile: then it's only not to be read now.)
    DAMAGED.store([&password, &token].iter().any(|r| r.is_err()) && was_open && lock::is_open() && lock::locks() == at, Ordering::SeqCst);
    let text = |r: Result<(String, bool), Unread>| r.map(|x| x.0).unwrap_or_default();
    into_client(&text(password), &text(token));
    true
}

/// Saves a renewed token. When the keyring doesn't take it, again a few times, as long as it's
/// still the token in use.
pub async fn save_token(v: String) {
    let once = |v: String| async move {
        let _one = ONE.lock().await;
        api::api().token() != v || UNSAVED.load(Ordering::SeqCst) || store(TOKEN, &v, seal_wanted()).await
    };
    if !once(v.clone()).await {
        tokio::spawn(async move {
            for wait in [5, 30, 120, 600] {
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                if once(v.clone()).await {
                    break;
                }
            }
        });
    }
}

/// Saves the login again, sealed with the app lock or not. False: the keyring didn't answer and
/// nothing may depend on the change (each half that was changed can be read either way).
async fn rewrite(seal: bool) -> bool {
    if stale().exists() {
        return !UNSAVED.load(Ordering::SeqCst) || {
            let (password, token) = api::api().login();
            store_both(&password, &token).await
        };
    }
    let mut parts = vec![];
    for kind in [PASSWORD, TOKEN] {
        match read(kind).await {
            Ok((v, sealed)) => parts.push((kind, v, sealed)),
            // Sealed with a lock that is long gone: nothing can read it, so it stays what it is.
            Err(Unread::Sealed) if lock::is_open() => {}
            Err(_) => return false,
        }
    }
    let mut any = false;
    for (kind, v, sealed) in &parts {
        any |= !v.is_empty();
        if !v.is_empty() && *sealed != seal && !store(*kind, v, seal).await {
            SEALED.store(true, Ordering::SeqCst);
            return false;
        }
    }
    SEALED.store(seal && any, Ordering::SeqCst);
    true
}

/// Seals or unseals the saved login to match [seal_wanted] (needs the app unlocked if sealed now).
/// False: not now; the next unlock does it.
pub async fn reseal() -> bool {
    let _one = ONE.lock().await;
    rewrite(seal_wanted()).await
}

/// Turning the app lock off (while unlocked): the login is saved without the lock's key, then that
/// goes. "Alerts while locked" starts from the most secure again the next time the lock is turned
/// on. False: the keyring didn't answer and the lock is still on.
/// Asked for when the app had been locked `at` times: when the lock came on meanwhile, it stays on.
pub async fn disable_lock(at: u32) -> bool {
    let _one = ONE.lock().await;
    if lock::locks() != at || !rewrite(false).await {
        return false;
    }
    if !lock::disable_since(at).await {
        let _ = rewrite(seal_wanted()).await;
        return false;
    }
    prefs::update(|p| p.alerts_while_locked = false);
    true
}

/// "Alerts while locked" changed (while unlocked): the login is sealed or unsealed to match. False:
/// the keyring didn't answer and nothing changed.
pub async fn set_alerts_while_locked(on: bool) -> bool {
    let _one = ONE.lock().await;
    let ok = rewrite(lock::enabled() && !on).await;
    // (Not saved, which is said: the login goes back to what the setting still says.)
    if ok && !prefs::change(|p| p.alerts_while_locked = on).1 {
        let _ = rewrite(seal_wanted()).await;
    }
    ok
}

/// Saves the server the setup screen just logged in to. Some(false): the login works now, but the keyring
/// didn't take it yet ([load] tries again). None: the server can't be saved, so nothing changed (a login
/// without its server would later go to the one from before).
pub async fn save_login(base: &str, username: &str, password: &str, token: &str, pin: &str, insecure: bool) -> Option<bool> {
    let _one = ONE.lock().await;
    let s = Server { base_url: base.to_string(), username: username.to_string(), allow_insecure: insecure && !pin.is_empty(), pinned_cert: if insecure { pin.to_string() } else { String::new() }, http_ack: base.to_lowercase().starts_with("http://"), login_id: gtk::glib::uuid_string_random().to_string() };
    // Until both are saved, what the keyring has is another server's.
    let had = stale().exists();
    super::guard::write_private(&stale(), b"1").ok()?;
    if !save_server(&s) {
        if !had {
            let _ = std::fs::remove_file(stale());
        }
        return None;
    }
    crate::refused::forget(api::SIGN_IN);
    UNSAVED.store(true, Ordering::SeqCst);
    KNOWN.store(true, Ordering::SeqCst);
    DAMAGED.store(false, Ordering::SeqCst);
    SEALED.store(false, Ordering::SeqCst);
    api::api().reload(&s.base_url, username, password, token, if s.allow_insecure { pin } else { "" }, s.http_ack);
    Some(store_both(password, token).await)
}

/// The login of this run isn't in the keyring yet.
pub fn unsaved() -> bool {
    UNSAVED.load(Ordering::SeqCst)
}

/// The saved password, for the setup screen (only reused for the same server and username). None:
/// the keyring didn't answer, so there may be one.
pub async fn saved_password() -> Option<String> {
    let _one = ONE.lock().await;
    if stale().exists() {
        return Some(if UNSAVED.load(Ordering::SeqCst) { api::api().login().0 } else { String::new() });
    }
    match read(PASSWORD).await {
        Ok((v, _)) => Some(v),
        Err(Unread::Sealed) => Some(String::new()),
        Err(Unread::Keyring) => None,
    }
}

/// Trusts `fingerprint` for the saved server from now on.
pub fn pin_saved_server(fingerprint: &str) {
    let mut s = server();
    s.pinned_cert = fingerprint.to_string();
    s.allow_insecure = true;
    // (Not saved: said, and asked again at the next start.)
    crate::saved::json(&s, |b| crate::intact::write(&path(), b));
    api::api().set_pin(fingerprint);
}

pub fn acknowledge_http() {
    let mut s = server();
    s.http_ack = true;
    // (Not saved: said, and asked again at the next start.)
    crate::saved::json(&s, |b| crate::intact::write(&path(), b));
    api::api().set_http_ok();
}

/// Logging out, first: the server goes, and the saved login is never used again. False: that isn't on the
/// disk, so nobody is logged out.
#[must_use]
pub async fn let_go() -> bool {
    let _one = ONE.lock().await;
    let had = stale().exists();
    if super::guard::write_private(&stale(), b"1").is_ok() && super::kept_copies::delete(&path()) && (std::fs::remove_file(path()).is_ok() || !path().exists()) {
        return true;
    }
    // Still logged in, then: the saved login is this server's.
    if !had {
        let _ = std::fs::remove_file(stale());
    }
    false
}

/// Log out: the server, the login and everything kept from it go. False: something is still there
/// (a login the keyring didn't let go of is never used again, and goes when it answers).
pub async fn forget() -> bool {
    let _one = ONE.lock().await;
    let noted = super::guard::write_private(&stale(), b"1").is_ok();
    UNSAVED.store(false, Ordering::SeqCst);
    let mut gone = true;
    for kind in [PASSWORD, TOKEN] {
        gone &= keyring::delete(kind.0).await;
    }
    if gone || noted {
        let _ = std::fs::remove_file(path());
        crate::refused::forget(api::SIGN_IN);
    }
    if gone {
        let _ = std::fs::remove_file(stale());
    }
    SEALED.store(false, Ordering::SeqCst);
    api::api().clear();
    gone && !path().exists()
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

#[cfg(test)]
mod tests {
    use super::keyring::fake::with;
    use super::*;

    fn item(kind: &str) -> String {
        with(|k| k.items.get(kind).map(|v| String::from_utf8_lossy(v).to_string()).unwrap_or_default())
    }
    fn silent_keyring(on: bool) {
        with(|k| k.silent = on);
    }

    /// The whole life of a login with a keyring that sometimes doesn't answer: nothing is ever
    /// deleted, replaced or remembered as gone because of that.
    #[tokio::test]
    async fn a_silent_keyring_changes_nothing() {
        let _ = std::fs::remove_dir_all(prefs::config_dir());
        lock::init();
        assert_eq!(save_login("https://nvr.example.org", "alice", "pw", "tok", "", false).await, Some(true));
        assert_eq!((item("password"), item("token")), ("pw".into(), "tok".into()));
        // A start with a silent keyring: not logged out, and read when it answers.
        KNOWN.store(false, Ordering::SeqCst);
        api::api().clear();
        silent_keyring(true);
        assert!(!load().await && silent());
        assert_eq!(saved_password().await, None);
        assert!(!reseal().await);
        silent_keyring(false);
        assert_eq!((item("password"), item("token")), ("pw".into(), "tok".into()));
        assert!(load().await && !silent());
        assert_eq!(api::api().login(), ("pw".to_string(), "tok".to_string()));
        // The keyring stops answering while running: the client keeps the login.
        silent_keyring(true);
        assert!(!load().await);
        assert_eq!(api::api().login(), ("pw".to_string(), "tok".to_string()));
        assert!(!lock::set_up("135792").await && !lock::enabled());
        silent_keyring(false);
        // The lock seals the login; a silent keyring can't undo or lose any of it.
        assert!(lock::set_up("135792").await && reseal().await && sealed());
        let sealed_items = (item("password"), item("token"));
        assert!(lock::is_sealed(&sealed_items.0) && lock::is_sealed(&sealed_items.1));
        silent_keyring(true);
        assert!(!disable_lock(lock::locks()).await && lock::enabled());
        assert!(!set_alerts_while_locked(true).await && !prefs::load().alerts_while_locked);
        lock::close();
        for _ in 0..7 {
            assert_eq!(lock::unlock_with_pin("999999").await, lock::PinResult::Unavailable);
        }
        assert_eq!(lock::lockout_remaining(), 0.0);
        silent_keyring(false);
        assert_eq!((item("password"), item("token")), sealed_items);
        // Locked: resealing isn't possible and changes nothing.
        assert!(!reseal().await);
        assert_eq!((item("password"), item("token")), sealed_items);
        assert_eq!(lock::unlock_with_pin("999999").await, lock::PinResult::Wrong);
        // The pepper is gone: not a wrong PIN, not counted, and no new one is made.
        let pepper = with(|k| k.items.remove("lock-pepper").unwrap());
        assert_eq!(lock::unlock_with_pin("135792").await, lock::PinResult::KeyGone);
        assert_eq!(item("lock-pepper"), "");
        with(|k| k.items.insert("lock-pepper".into(), pepper));
        assert_eq!(lock::unlock_with_pin("135792").await, lock::PinResult::Ok);
        // "Alerts while locked": the login follows it.
        assert!(set_alerts_while_locked(true).await && !sealed() && item("password") == "pw" && prefs::load().alerts_while_locked);
        assert!(set_alerts_while_locked(false).await && sealed() && lock::is_sealed(&item("token")));
        // The keyring reads but takes no changes: the lock stays on, the login stays readable.
        with(|k| k.read_only = true);
        assert!(!disable_lock(lock::locks()).await && lock::enabled());
        with(|k| k.read_only = false);
        assert!(load().await);
        assert_eq!(api::api().login(), ("pw".to_string(), "tok".to_string()));
        assert!(disable_lock(lock::locks()).await && !lock::enabled());
        assert_eq!((item("password"), item("token")), ("pw".into(), "tok".into()));
        // Another server while the keyring is silent: the old login is never sent to it.
        silent_keyring(true);
        assert!(save_login("https://other.example.org", "bob", "pw2", "tok2", "", false).await == Some(false) && unsaved());
        silent_keyring(false);
        assert_eq!(item("password"), "pw");
        UNSAVED.store(false, Ordering::SeqCst); // the app was closed before it could be saved
        KNOWN.store(false, Ordering::SeqCst);
        assert!(load().await);
        assert_eq!(api::api().login(), (String::new(), String::new()));
        assert_eq!((item("password"), item("token")), (String::new(), String::new()));
        // … and when the app stays open it's saved as soon as the keyring answers.
        silent_keyring(true);
        assert_eq!(save_login("https://other.example.org", "bob", "pw2", "tok2", "", false).await, Some(false));
        assert!(!load().await);
        silent_keyring(false);
        assert!(load().await && !unsaved());
        assert_eq!((item("password"), item("token")), ("pw2".into(), "tok2".into()));
        // Logged out while the keyring is silent: gone for good, also at the next start.
        silent_keyring(true);
        assert!(!forget().await && !configured());
        silent_keyring(false);
        assert_eq!(saved_password().await, Some(String::new()));
        assert!(load().await);
        assert_eq!((item("password"), item("token")), (String::new(), String::new()));
        assert!(!stale().exists());
        // A server that can't be saved: nothing changes, and the new login isn't kept for the old server.
        assert_eq!(save_login("https://nvr.example.org", "alice", "pw", "tok", "", false).await, Some(true));
        std::fs::rename(path(), prefs::config_dir().join("kept")).unwrap();
        std::fs::create_dir_all(path().join("in-the-way")).unwrap();
        assert_eq!(save_login("https://other.example.org", "bob", "pw2", "tok2", "", false).await, None);
        assert_eq!((item("password"), item("token")), ("pw".into(), "tok".into()));
        assert_eq!(api::api().login(), ("pw".to_string(), "tok".to_string()));
        assert!(!stale().exists());
        // Nor can it be logged out of then.
        assert!(!let_go().await && !stale().exists());
        std::fs::remove_dir_all(path()).unwrap();
        // "Alerts while locked" that can't be saved: the login stays as the setting still says. (The link leads to a
        // place where nobody can write, root neither.)
        assert!(lock::set_up("135792").await && reseal().await && sealed());
        std::fs::remove_file(prefs::path()).unwrap();
        std::os::unix::fs::symlink("/proc/none/settings.json", prefs::path()).unwrap();
        assert!(set_alerts_while_locked(true).await && sealed() && lock::is_sealed(&item("password")) && lock::is_sealed(&item("token")));
        assert!(disable_lock(lock::locks()).await);
        assert!(crate::intact::forget(&prefs::config_dir()));
        // A damaged file: what can still be read is used, and the file as it was is kept.
        std::fs::write(path(), r#"{"base_url":"https://nvr.example.org","username":"alice","http_ack":"?"}"#).unwrap();
        assert_eq!((server().base_url.as_str(), server().http_ack), ("https://nvr.example.org", false));
        assert!(!crate::intact::complete(&path()));
        let _ = std::fs::remove_dir_all(prefs::config_dir());
    }
}
