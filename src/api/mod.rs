// SPDX-License-Identifier: GPL-3.0-only
//! The client for the person's Frigate server (FrigateApi.kt). Login is Frigate's own
//! frigate_token cookie (the web UI's); it's only ever sent to the configured server, never across a
//! redirect to anywhere else, and plain http is only used after the person confirmed it. A 401 logs
//! in again with the saved username and password, like Android's interceptor.

pub mod sent_on;
pub mod dial;
pub mod faces;
pub mod frigate;
pub mod json;
pub mod proxy;
pub mod tls;
pub mod ws;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use anyhow::{Result, anyhow};
use reqwest::Method;
use serde_json::Value;

pub use json::J;

use crate::i18n::{f, t};

pub const USER_AGENT: &str = concat!("FrigateCtrl/", env!("CARGO_PKG_VERSION"), " (Linux)");
const COOKIE: &str = "frigate_token";
/// The one saved login, in refused.rs.
pub const SIGN_IN: &str = "frigate";
/// Largest snapshot or thumbnail read into memory (a 4K JPEG is a few MB).
pub const MAX_IMAGE_BYTES: usize = 24 * 1024 * 1024;

/// An error the server answered with, in words a person understands.
#[derive(Debug)]
pub struct ApiError {
    pub code: u16,
    pub message: String,
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ApiError {}

/// A login: server, username, password.
pub type Who = (String, String, String);

#[derive(Default)]
struct State {
    base: String,
    token: String,
    pin: String,
    http_ok: bool,
    user: String,
    password: String,
    /// While setting up, nothing is saved until the login worked.
    persist: bool,
    /// For what is read, and for changes ([sent_on]).
    client: Option<(String, reqwest::Client, reqwest::Client)>,
}

/// The last sign-in was answered by something else (a proxy, the Wi-Fi's sign-in page).
static NOT_FRIGATE: AtomicBool = AtomicBool::new(false);

/// Why the server wants a login: a session that ended, or a saved login that can't be read now.
fn rejected() -> String {
    if let Some(why) = unread() {
        return why;
    }
    if NOT_FRIGATE.load(Ordering::SeqCst) {
        return t("Something else answered instead of Frigate. Is a proxy or this Wi-Fi asking you to sign in?").into();
    }
    t("Session expired — log in again").into()
}

/// [error] says that only a new login helps.
pub fn login_wanted(error: &str) -> bool {
    !crate::data::session::silent() && (crate::data::session::damaged() || error == t("Session expired — log in again"))
}

/// While the keyring doesn't answer, or the saved login can't be opened any more: that, never "not signed in".
fn unread() -> Option<String> {
    if crate::data::session::damaged() {
        return Some(t("This sign-in can't be read any more. Sign in again.").into());
    }
    crate::data::session::silent().then(|| t("This phone's keyring isn't answering, so your saved login can't be read. It's still there; FrigateCtrl keeps trying.").into())
}

pub struct Api {
    st: RwLock<State>,
    /// The server's certificate no longer matches the trusted one: the UI offers to trust it again.
    pub cert_changed: Arc<AtomicBool>,
}

static API: OnceLock<Api> = OnceLock::new();

pub fn api() -> &'static Api {
    API.get_or_init(|| Api { st: RwLock::new(State { persist: true, ..Default::default() }), cert_changed: Arc::new(AtomicBool::new(false)) })
}

/// ntfy and other hosts: normal checks, no cookie.
pub fn other_client(https_only: bool) -> reqwest::Client {
    reqwest::Client::builder().referer(false).user_agent(USER_AGENT).https_only(https_only).connect_timeout(std::time::Duration::from_secs(20)).build().expect("http client")
}

pub fn has_scheme(input: &str) -> bool {
    let s = input.trim().to_lowercase();
    s.starts_with("http://") || s.starts_with("https://")
}

/// scheme, host and port of an address.
pub fn origin(u: &str) -> Option<(String, String, u16)> {
    let p = url::Url::parse(u).ok()?;
    Some((p.scheme().to_string(), p.host_str()?.to_lowercase(), p.port_or_known_default()?))
}

pub fn host_of(base: &str) -> String {
    url::Url::parse(base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| base.to_string())
}

/// A path segment: everything but unreserved characters escaped.
pub fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+', "%20")
}

/// Control characters out, at most 200 characters: what a server says is shown as plain text.
pub fn clean_message(s: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        if c.is_control() {
            if !space {
                out.push(' ');
                space = true;
            }
        } else {
            out.push(c);
            space = false;
        }
    }
    out.trim().chars().take(200).collect()
}

impl Api {
    #[cfg(test)]
    fn for_test(base: &str) -> Api {
        Api { st: RwLock::new(State { base: base.into(), http_ok: true, ..Default::default() }), cert_changed: Arc::new(AtomicBool::new(false)) }
    }

    pub fn base(&self) -> String {
        self.st.read().unwrap().base.clone()
    }
    /// The password and the token in use.
    pub fn login(&self) -> (String, String) {
        let s = self.st.read().unwrap();
        (s.password.clone(), s.token.clone())
    }

    pub fn token(&self) -> String {
        self.st.read().unwrap().token.clone()
    }


    /// The saved server and login (start, unlocking, after setup).
    pub fn reload(&self, base: &str, user: &str, password: &str, token: &str, pin: &str, http_ok: bool) {
        let mut s = self.st.write().unwrap();
        s.base = base.trim_end_matches('/').to_string();
        s.user = user.to_string();
        s.password = password.to_string();
        s.token = token.to_string();
        s.pin = pin.to_string();
        s.http_ok = http_ok;
        s.persist = true;
        s.client = None;
        self.cert_changed.store(false, Ordering::SeqCst);
    }

    /// The app locked with a sealed login: forget it until it's unlocked again.
    pub fn lock_down(&self) {
        let mut s = self.st.write().unwrap();
        s.token.clear();
        s.password.clear();
        s.client = None;
    }

    pub fn clear(&self) {
        *self.st.write().unwrap() = State { persist: true, ..Default::default() };
    }

    pub fn set_pin(&self, pin: &str) {
        let mut s = self.st.write().unwrap();
        s.pin = pin.to_string();
        s.client = None;
        self.cert_changed.store(false, Ordering::SeqCst);
    }

    pub fn set_http_ok(&self) {
        self.st.write().unwrap().http_ok = true;
    }

    pub fn url(&self, path: &str) -> String {
        if path.starts_with("http") {
            path.to_string()
        } else if path.starts_with('/') {
            format!("{}{}", self.base(), path)
        } else {
            format!("{}/{}", self.base(), path)
        }
    }

    fn build_client(base: &str, pin: &str, changed: Arc<AtomicBool>, timeout: Option<u64>, changes: bool) -> Result<reqwest::Client> {
        let base_origin = origin(base);
        let mut b = reqwest::Client::builder().referer(false)
            .user_agent(USER_AGENT)
            .connect_timeout(std::time::Duration::from_secs(10))
            // Requests always start at the person's server: never follow one somewhere else.
            .redirect(reqwest::redirect::Policy::custom(move |a| {
                if a.previous().len() > 5 {
                    return a.stop();
                }
                if origin(a.url().as_str()) != base_origin {
                    return a.stop();
                }
                match sent_on::refuse(&a).filter(|_| changes) {
                    Some(e) => a.error(e),
                    None => a.follow(),
                }
            }));
        if let Some(s) = timeout {
            b = b.read_timeout(std::time::Duration::from_secs(s));
        }
        if base.starts_with("https://") {
            b = b.use_preconfigured_tls(tls::client_config(pin, changed));
        }
        Ok(b.build()?)
    }

    /// The shared client for the server (pinned certificate, same-server redirects).
    pub fn client(&self, changes: bool) -> Result<reqwest::Client> {
        {
            let s = self.st.read().unwrap();
            let key = format!("{}|{}", s.base, s.pin);
            if let Some((k, read, change)) = &s.client {
                if *k == key {
                    return Ok(if changes { change.clone() } else { read.clone() });
                }
            }
        }
        let mut s = self.st.write().unwrap();
        let key = format!("{}|{}", s.base, s.pin);
        let build = |changes| Self::build_client(&s.base, &s.pin, self.cert_changed.clone(), Some(30), changes);
        let (read, change) = (build(false)?, build(true)?);
        s.client = Some((key, read.clone(), change.clone()));
        Ok(if changes { change } else { read })
    }

    /// A client without a read timeout, for long downloads and live streams.
    pub fn stream_client(&self) -> Result<reqwest::Client> {
        let (base, pin) = {
            let s = self.st.read().unwrap();
            (s.base.clone(), s.pin.clone())
        };
        Self::build_client(&base, &pin, self.cert_changed.clone(), None, false)
    }

    /// Refuses plain http unless confirmed, and anything not on the server.
    pub fn check_url(&self, url: &str) -> Result<()> {
        let s = self.st.read().unwrap();
        if s.base.is_empty() {
            return Err(anyhow!(unread().unwrap_or_else(|| t("Not signed in").into())));
        }
        if origin(url) != origin(&s.base) {
            return Err(anyhow!(f("Blocked an unencrypted (http) connection to {a0}", &[("a0", &host_of(url) as &dyn std::fmt::Display)])));
        }
        if url.starts_with("http://") && !s.http_ok {
            return Err(anyhow!(f("Blocked an unencrypted (http) connection to {a0}", &[("a0", &host_of(url) as &dyn std::fmt::Display)])));
        }
        Ok(())
    }

    /// Adds the login cookie to a request for the server.
    pub fn authed(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let token = self.token();
        if token.is_empty() { rb } else { rb.header("Cookie", format!("{COOKIE}={token}")) }
    }

    /// The login in use: server, username, password.
    pub fn who(&self) -> Who {
        let s = self.st.read().unwrap();
        (s.base.clone(), s.user.clone(), s.password.clone())
    }

    /// `v` as the token of the login `who`, and whether it is to be saved. None: you logged out or in as somebody
    /// else since the request went out, so it isn't used.
    fn renew(&self, who: &Who, v: &str) -> Option<bool> {
        let mut s = self.st.write().unwrap();
        if s.base.is_empty() || (&s.base, &s.user, &s.password) != (&who.0, &who.1, &who.2) {
            return None;
        }
        s.token = v.to_string();
        Some(s.persist)
    }

    /// Picks up a refreshed token from an answer to a request of `who` (Frigate renews it as it nears expiry).
    pub async fn take_token(&self, who: &Who, resp: &reqwest::Response) {
        for sc in resp.headers().get_all("set-cookie") {
            let Ok(sc) = sc.to_str() else { continue };
            let Some(rest) = sc.strip_prefix(&format!("{COOKIE}=")) else { continue };
            let v = rest.split(';').next().unwrap_or("").to_string();
            if v.is_empty() || v == self.token() {
                continue;
            }
            if self.renew(who, &v) == Some(true) {
                crate::data::session::save_token(v).await;
            }
        }
    }

    /// Logs in again with the saved username and password (after a 401 to a request with the token `used`). True when there
    /// is a new token. One request does it, the others wait for its answer; a password that Frigate refused stays here.
    /// (A proxy's own 401 asks for the password each time too: Frigate's nginx also answers 401 with a page to everything but
    /// the login, so only the answer to the login itself tells the two apart.)
    async fn relogin(&self, who: &Who, used: &str) -> bool {
        static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        static FAILED: AtomicU32 = AtomicU32::new(0);
        let (base, user, password) = who;
        if user.is_empty() || password.is_empty() {
            return false;
        }
        let before = FAILED.load(Ordering::SeqCst);
        let _one = ONE.lock().await;
        if self.who() != *who {
            return false;
        }
        if self.token() != used {
            return true;
        }
        // The one that went ahead was refused, or didn't get through: nor would this one.
        if self.known_refused() || FAILED.load(Ordering::SeqCst) != before {
            return false;
        }
        let Ok(c) = self.client(true) else { return false };
        match do_login(&c, base, user, password).await {
            Ok(tok) if !tok.is_empty() => {
                if self.renew(who, &tok).is_none() {
                    return false;
                }
                NOT_FRIGATE.store(false, Ordering::SeqCst);
                crate::refused::forget(SIGN_IN);
                crate::data::session::save_token(tok).await;
                true
            }
            r => {
                NOT_FRIGATE.store(r.as_ref().is_err_and(|e| e.downcast_ref::<ApiError>().is_some_and(|e| e.code == 0)), Ordering::SeqCst);
                if code_of_result(&r) == 401 && self.who() == *who {
                    crate::refused::remember(SIGN_IN, &crate::data::session::server().mark());
                }
                FAILED.fetch_add(1, Ordering::SeqCst);
                false
            }
        }
    }

    /// Frigate refused the saved password: it isn't sent again by itself.
    pub fn known_refused(&self) -> bool {
        let saved = { let s = self.st.read().unwrap(); s.persist && !s.password.is_empty() };
        saved && crate::refused::is(SIGN_IN, &crate::data::session::server().mark())
    }

    /// Sends a request to the server, with the login, logging in again once on a 401.
    pub async fn send(&self, method: Method, url: &str, body: Option<Vec<u8>>, extra: &[(&str, String)]) -> Result<reqwest::Response> {
        self.check_url(url)?;
        if self.known_refused() {
            return Err(ApiError { code: 401, message: rejected() }.into());
        }
        let mut tried = false;
        let who = self.who();
        loop {
            let used = self.token();
            let mut rb = self.authed(self.client(method != Method::GET)?.request(method.clone(), url));
            for (k, v) in extra {
                rb = rb.header(*k, v);
            }
            if let Some(b) = &body {
                rb = rb.header("Content-Type", "application/json").body(b.clone());
            }
            let resp = match rb.send().await {
                Ok(r) => r,
                Err(e) => return Err(anyhow!(self.describe(&e))),
            };
            if resp.status().as_u16() != 401 {
                self.take_token(&who, &resp).await;
            } else if !tried {
                tried = true;
                if self.relogin(&who, &used).await {
                    continue;
                }
            }
            return Ok(resp);
        }
    }

    /// A transport error in words (a changed pinned certificate gets its own explanation).
    pub fn describe(&self, e: &reqwest::Error) -> String {
        if self.cert_changed.load(Ordering::SeqCst) {
            return t("The server's certificate has changed since you trusted it. If you replaced it yourself, check and trust the new one in Settings › Server & login.").to_string();
        }
        if let Some(said) = sent_on::message(e) {
            return said;
        }
        if e.is_redirect() {
            return t("The server redirected to another address").to_string();
        }
        root_cause(e)
    }

    /// GET a path; the body as text. Errors carry Frigate's own message.
    pub async fn get_text(&self, path: &str) -> Result<String> {
        let resp = self.send(Method::GET, &self.url(path), None, &[]).await?;
        let code = resp.status().as_u16();
        if code == 401 {
            return Err(ApiError { code, message: rejected() }.into());
        }
        let text = resp.text().await.unwrap_or_default();
        if !(200..300).contains(&code) {
            return Err(ApiError { code, message: f("HTTP {a0} for {a1}", &[("a0", &code as &dyn std::fmt::Display), ("a1", &path.split('?').next().unwrap_or(path) as &dyn std::fmt::Display)]) }.into());
        }
        Ok(text)
    }

    pub async fn get_json(&self, path: &str) -> Result<Value> {
        let text = self.get_text(path).await?;
        let text = text.trim();
        if text.is_empty() {
            return Ok(Value::Null);
        }
        // A broken answer (a proxy's error page, a cut-off reply) is an error, not "nothing there".
        serde_json::from_str(text).map_err(|_| ApiError { code: 0, message: t("The server's answer couldn't be read").into() }.into())
    }

    /// POST/PATCH/DELETE with Frigate's message on failure ("No recordings found for time range").
    pub async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<String> {
        let b = body.map(|v| v.to_string().into_bytes()).or_else(|| (method != Method::GET && method != Method::DELETE).then(Vec::new));
        let resp = self.send(method, &self.url(path), b, &[]).await?;
        let code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if code == 401 {
            return Err(ApiError { code, message: rejected() }.into());
        }
        if !(200..300).contains(&code) {
            return Err(ApiError { code, message: server_message(code, &text) }.into());
        }
        Ok(text)
    }

    /// Bytes of a picture on the server (null when it can't be had or is implausibly large).
    pub async fn bytes(&self, path_or_url: &str) -> Option<Vec<u8>> {
        let resp = self.send(Method::GET, &self.url(path_or_url), None, &[]).await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        if resp.content_length().map(|l| l as usize > MAX_IMAGE_BYTES).unwrap_or(false) {
            return None;
        }
        use futures_util::StreamExt;
        let mut out = Vec::new();
        let mut s = resp.bytes_stream();
        while let Some(chunk) = s.next().await {
            let c = chunk.ok()?;
            out.extend_from_slice(&c);
            if out.len() > MAX_IMAGE_BYTES {
                return None;
            }
        }
        Some(out)
    }
}

/// Frigate's message from an error answer, or a short description of the code.
pub fn server_message(code: u16, text: &str) -> String {
    let msg = serde_json::from_str::<Value>(text).ok().and_then(|j| j.s("message").or_else(|| j.s("detail"))).map(|m| clean_message(&m)).filter(|m| !m.is_empty());
    match msg {
        Some(m) => m,
        None if code == 403 => t("Your Frigate user needs the admin role for this").into(),
        None => f("HTTP {a0}", &[("a0", &code as &dyn std::fmt::Display)]),
    }
}

/// POST /api/login; the token from the answer's cookie ("" when the server sets none).
pub async fn do_login(c: &reqwest::Client, base: &str, user: &str, password: &str) -> Result<String> {
    let body = serde_json::json!({"user": user, "password": password}).to_string();
    let resp = c.post(format!("{base}/api/login")).header("Content-Type", "application/json").body(body).send().await.map_err(|e| anyhow!(sent_on::message(&e).unwrap_or_else(|| root_cause(&e))))?;
    let code = resp.status().as_u16();
    if code == 401 {
        // Only Frigate's own no counts, not that of a proxy or a VPN's sign-in page in front of it.
        let proxy = resp.headers().get("www-authenticate").and_then(|v| v.to_str().ok()).is_some_and(|v| !v.to_ascii_lowercase().starts_with("bearer"));
        if proxy || resp.text().await.unwrap_or_default().trim_start().starts_with('<') {
            return Err(ApiError { code: 0, message: t("That doesn't look like a Frigate server").into() }.into());
        }
        return Err(ApiError { code, message: t("Wrong username or password").into() }.into());
    }
    if code == 400 || code == 403 {
        return Err(ApiError { code, message: t("Wrong username or password").into() }.into());
    }
    if !(200..300).contains(&code) {
        return Err(ApiError { code, message: f("Login failed: HTTP {a0}", &[("a0", &code as &dyn std::fmt::Display)]) }.into());
    }
    for sc in resp.headers().get_all("set-cookie") {
        if let Some(rest) = sc.to_str().ok().and_then(|s| s.strip_prefix(&format!("{COOKIE}="))) {
            let v = rest.split(';').next().unwrap_or("");
            if !v.is_empty() {
                return Ok(v.to_string());
            }
        }
    }
    Ok(String::new())
}

/// Logs in against a server that isn't saved yet and checks it's a Frigate with this login.
/// Returns the token ("" when the server has authentication off).
pub async fn login(base: &str, user: &str, password: &str, pin: &str, http_ok: bool) -> Result<String> {
    if base.starts_with("http://") && !http_ok {
        return Err(anyhow!(t("Blocked an unencrypted (http) connection")));
    }
    let changed = Arc::new(AtomicBool::new(false));
    let c = Api::build_client(base, pin, changed.clone(), Some(30), false)?;
    let token = if user.is_empty() { String::new() } else { do_login(&Api::build_client(base, pin, changed, Some(30), true)?, base, user, password).await? };
    let mut rb = c.get(format!("{base}/api/config"));
    if !token.is_empty() {
        rb = rb.header("Cookie", format!("{COOKIE}={token}"));
    }
    let r = rb.send().await.map_err(|e| anyhow!(root_cause(&e)))?;
    let code = r.status().as_u16();
    if code == 401 || code == 403 {
        return Err(ApiError { code, message: t("Server requires a login").into() }.into());
    }
    if !(200..300).contains(&code) {
        return Err(ApiError { code, message: f("Server answered HTTP {a0}", &[("a0", &code as &dyn std::fmt::Display)]) }.into());
    }
    let body = r.text().await.unwrap_or_default();
    if !body.trim_start().starts_with('{') || !body.contains("cameras") {
        return Err(ApiError { code: 0, message: t("That doesn't look like a Frigate server").into() }.into());
    }
    Ok(token)
}

/// Why a request failed, in plain words (never the system's own text).
pub fn root_cause(e: &dyn std::error::Error) -> String {
    crate::plain::error(e)
}

/// True when a failure is about the certificate (untrusted, wrong name, changed), not reaching the server.
pub fn is_cert_error(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}").to_lowercase();
    s.contains("certificate") || s.contains("unknownissuer") || s.contains("invalid peer") || s.contains("notvalidforname") || s.contains("trust anchor")
}

/// True when https didn't work because nothing answered over TLS (a plain http server, nothing listening).
pub fn is_no_https(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}").to_lowercase();
    !is_cert_error(e) && !s.contains("dns") && !s.contains("failed to lookup") && e.downcast_ref::<ApiError>().is_none()
}

fn code_of_result<T>(r: &Result<T>) -> u16 {
    r.as_ref().err().map(code_of).unwrap_or(0)
}

pub fn code_of(e: &anyhow::Error) -> u16 {
    e.downcast_ref::<ApiError>().map(|a| a.code).unwrap_or(0)
}

#[cfg(test)]
mod cause_tests {
    use crate::plain::cause as plain_cause;

    #[test]
    fn system_reasons_in_plain_words() {
        assert_eq!(plain_cause("Network is unreachable (os error 101)"), "No network connection");
        assert_eq!(plain_cause("Connection refused (os error 111)"), "The server refused the connection");
        assert_eq!(plain_cause("No route to host (os error 113)"), "The server didn't answer");
        assert_eq!(plain_cause("Connection timed out (os error 110)"), "The server didn't answer");
        // Any other reason keeps its words and loses the number.
        assert_eq!(plain_cause("Connection reset by peer (os error 104)"), "The connection was interrupted");
        assert_eq!(plain_cause("certificate has expired"), "certificate has expired");
        assert_eq!(plain_cause("odd (os error x)"), "odd");
        assert_eq!(plain_cause(""), "");
    }
}

#[cfg(test)]
mod late_tests {
    use super::*;

    #[test]
    fn a_token_that_comes_after_logging_out_isnt_used() {
        let a = Api::for_test("");
        a.reload("https://frigate.example.org", "alice", "pw", "old", "", false);
        let who = a.who();
        assert_eq!(a.renew(&who, "new"), Some(true));
        assert_eq!(a.token(), "new");
        // Somebody else, another server, a new password; logged out.
        for (base, user, pw) in [("https://frigate.example.org", "bob", "pw"), ("https://other.example.org", "alice", "pw"), ("https://frigate.example.org", "alice", "pw2")] {
            a.reload(base, user, pw, "theirs", "", false);
            assert_eq!(a.renew(&who, "late"), None);
            assert_eq!(a.token(), "theirs");
        }
        a.clear();
        assert_eq!(a.renew(&who, "late"), None);
        assert!(a.token().is_empty());
    }
}

#[cfg(test)]
mod redirect_tests {
    use super::*;

    async fn send(base: &str, m: Method) -> std::result::Result<(), String> {
        let a = Api::for_test(base);
        a.call(m, "/old", None).await.map(|_| ()).map_err(|e| e.to_string())
    }

    #[tokio::test]
    async fn a_change_that_would_go_on_as_a_get_isnt_done() {
        use reqwest::Method;
        for status in [301, 302, 303] {
            for m in [Method::DELETE, Method::POST, Method::PUT, Method::PATCH] {
                let (base, seen) = sent_on::server(status, "/new", "{}");
                let e = send(&base, m.clone()).await.unwrap_err();
                assert!(e.contains("(127.0.0.1), so it wasn't carried out"), "{status} {m}: {e}");
                // Sent once, and nothing went on.
                let seen = seen.lock().unwrap();
                assert!(seen.len() == 1 && seen[0].ends_with("/old"), "{seen:?}");
            }
        }
        // With 307 and 308 the change itself goes on, and what is only read may always go on.
        for (status, m) in [(307, Method::DELETE), (308, Method::POST), (302, Method::GET)] {
            let (base, seen) = sent_on::server(status, "/new", "{}");
            send(&base, m.clone()).await.unwrap();
            let seen = seen.lock().unwrap();
            assert!(seen.len() == 2 && seen[1] == format!("{m} /new"), "{seen:?}");
        }
        // To another server never, whatever the status.
        for status in [301, 302, 303, 307, 308] {
            let (other, there) = sent_on::server(200, "", "{}");
            let (base, seen) = sent_on::server(status, &format!("{other}/new"), "{}");
            assert!(send(&base, Method::POST).await.is_err());
            assert!(seen.lock().unwrap().len() == 1 && there.lock().unwrap().is_empty());
        }
    }
}

#[cfg(test)]
mod refused_tests {
    use super::*;

    /// A stand-in Frigate: nobody's token is good, and the sign-in gets `answer`. The requests it got.
    fn server(answer: &'static str) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (at, seen) = (l.local_addr().unwrap(), Arc::new(std::sync::Mutex::new(vec![])));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                let line = String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").replace(" HTTP/1.1", "");
                let head = if line == "POST /api/login" { answer } else { "401 Unauthorized\r\nContent-Length: 0" };
                log.lock().unwrap().push(line);
                // (The others wait meanwhile.)
                std::thread::sleep(std::time::Duration::from_millis(20));
                let _ = write!(c, "HTTP/1.1 {}", if head.contains("\r\n\r\n") { head.replacen("\r\n", "\r\nConnection: close\r\n", 1) } else { format!("{head}\r\nConnection: close\r\n\r\n") });
            }
        });
        (format!("http://{at}"), seen)
    }

    const NO: &str = "401 Unauthorized\r\nContent-Length: 26\r\n\r\n{\"message\":\"Login failed\"}";

    #[tokio::test]
    async fn several_requests_send_the_password_once() {
        let (base, seen) = server(NO);
        let a = Api::for_test("");
        a.reload(&base, "alice", "pw", "old", "", true);
        // (Not the mark of this process, which other tests take away: only what one round of requests does.)
        let all = futures_util::future::join_all((0..6).map(|_| a.get_text("/api/config"))).await;
        assert!(all.iter().all(|r| code_of(r.as_ref().unwrap_err()) == 401));
        assert_eq!(seen.lock().unwrap().iter().filter(|l| *l == "POST /api/login").count(), 1);
    }

    #[tokio::test]
    async fn whose_no_it_is() {
        for (answer, code) in [
            (NO, 401),
            ("401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 2\r\n\r\n{}", 0),
            ("401 Unauthorized\r\nContent-Length: 13\r\n\r\n<html></html>", 0),
            ("429 Too Many Requests\r\nContent-Length: 2\r\n\r\n{}", 429),
            ("502 Bad Gateway\r\nContent-Length: 2\r\n\r\n{}", 502),
        ] {
            let (base, _) = server(answer);
            assert_eq!(code_of(&do_login(&other_client(false), &base, "alice", "pw").await.unwrap_err()), code, "{answer}");
        }
    }
}
