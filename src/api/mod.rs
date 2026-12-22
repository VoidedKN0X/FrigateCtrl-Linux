// SPDX-License-Identifier: GPL-3.0-only
//! The client for the person's Frigate server (FrigateApi.kt). Login is Frigate's own
//! frigate_token cookie (the web UI's); it's only ever sent to the configured server, never across a
//! redirect to anywhere else, and plain http is only used after the person confirmed it. A 401 logs
//! in again with the saved username and password, like Android's interceptor.

pub mod frigate;
pub mod json;
pub mod proxy;
pub mod tls;
pub mod ws;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use anyhow::{Result, anyhow};
use reqwest::Method;
use serde_json::Value;

pub use json::J;

use crate::i18n::{f, t};

pub const USER_AGENT: &str = concat!("FrigateCtrl/", env!("CARGO_PKG_VERSION"), " (Linux)");
const COOKIE: &str = "frigate_token";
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
    client: Option<(String, reqwest::Client)>,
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
    reqwest::Client::builder().user_agent(USER_AGENT).https_only(https_only).connect_timeout(std::time::Duration::from_secs(20)).build().expect("http client")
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
    pub fn base(&self) -> String {
        self.st.read().unwrap().base.clone()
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

    fn build_client(base: &str, pin: &str, changed: Arc<AtomicBool>, timeout: Option<u64>) -> Result<reqwest::Client> {
        let base_origin = origin(base);
        let mut b = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(std::time::Duration::from_secs(10))
            // Requests always start at the person's server: never follow one somewhere else.
            .redirect(reqwest::redirect::Policy::custom(move |a| {
                if a.previous().len() > 5 {
                    return a.stop();
                }
                if origin(a.url().as_str()) == base_origin { a.follow() } else { a.stop() }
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
    pub fn client(&self) -> Result<reqwest::Client> {
        {
            let s = self.st.read().unwrap();
            let key = format!("{}|{}", s.base, s.pin);
            if let Some((k, c)) = &s.client {
                if *k == key {
                    return Ok(c.clone());
                }
            }
        }
        let mut s = self.st.write().unwrap();
        let key = format!("{}|{}", s.base, s.pin);
        let c = Self::build_client(&s.base, &s.pin, self.cert_changed.clone(), Some(30))?;
        s.client = Some((key, c.clone()));
        Ok(c)
    }

    /// A client without a read timeout, for long downloads and live streams.
    pub fn stream_client(&self) -> Result<reqwest::Client> {
        let (base, pin) = {
            let s = self.st.read().unwrap();
            (s.base.clone(), s.pin.clone())
        };
        Self::build_client(&base, &pin, self.cert_changed.clone(), None)
    }

    /// Refuses plain http unless confirmed, and anything not on the server.
    pub fn check_url(&self, url: &str) -> Result<()> {
        let s = self.st.read().unwrap();
        if s.base.is_empty() {
            return Err(anyhow!(t("Not signed in")));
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

    /// Picks up a refreshed token from an answer (Frigate renews it as it nears expiry).
    pub async fn take_token(&self, resp: &reqwest::Response) {
        for sc in resp.headers().get_all("set-cookie") {
            let Ok(sc) = sc.to_str() else { continue };
            let Some(rest) = sc.strip_prefix(&format!("{COOKIE}=")) else { continue };
            let v = rest.split(';').next().unwrap_or("").to_string();
            if v.is_empty() || v == self.token() {
                continue;
            }
            let persist = {
                let mut s = self.st.write().unwrap();
                s.token = v.clone();
                s.persist
            };
            if persist {
                crate::data::session::save_token(v).await;
            }
        }
    }

    /// Logs in again with the saved username and password (after a 401). True when a new token came.
    async fn relogin(&self) -> bool {
        let (base, user, password) = {
            let s = self.st.read().unwrap();
            (s.base.clone(), s.user.clone(), s.password.clone())
        };
        if user.is_empty() || password.is_empty() {
            return false;
        }
        let Ok(c) = self.client() else { return false };
        match do_login(&c, &base, &user, &password).await {
            Ok(tok) if !tok.is_empty() => {
                self.st.write().unwrap().token = tok.clone();
                crate::data::session::save_token(tok).await;
                true
            }
            _ => false,
        }
    }

    /// Sends a request to the server, with the login, logging in again once on a 401.
    pub async fn send(&self, method: Method, url: &str, body: Option<Vec<u8>>, extra: &[(&str, String)]) -> Result<reqwest::Response> {
        self.check_url(url)?;
        let mut tried = false;
        loop {
            let mut rb = self.authed(self.client()?.request(method.clone(), url));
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
            self.take_token(&resp).await;
            if resp.status().as_u16() == 401 && !tried {
                tried = true;
                if self.relogin().await {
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
            return Err(ApiError { code, message: t("Session expired — log in again").into() }.into());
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
            return Err(ApiError { code, message: t("Session expired — log in again").into() }.into());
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
    let resp = c.post(format!("{base}/api/login")).header("Content-Type", "application/json").body(body).send().await.map_err(|e| anyhow!(root_cause(&e)))?;
    let code = resp.status().as_u16();
    if code == 401 || code == 400 || code == 403 {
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
    let c = Api::build_client(base, pin, changed, Some(30))?;
    let token = if user.is_empty() { String::new() } else { do_login(&c, base, user, password).await? };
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

pub fn root_cause(e: &dyn std::error::Error) -> String {
    let mut cur: &dyn std::error::Error = e;
    while let Some(next) = cur.source() {
        cur = next;
    }
    let s = cur.to_string();
    plain_cause(&if s.is_empty() { e.to_string() } else { s })
}

/// The system's reason in words for a person: "Network is unreachable (os error 101)" becomes
/// "No network connection"; any other reason only loses its "(os error N)".
pub fn plain_cause(s: &str) -> String {
    let (text, code) = match s.rfind(" (os error ") {
        Some(i) if s.ends_with(')') => (s[..i].trim(), s[i + 11..s.len() - 1].parse::<i32>().ok()),
        _ => (s.trim(), None),
    };
    match code {
        // ENETDOWN, ENETUNREACH
        Some(100 | 101) => t("No network connection").to_string(),
        // ECONNREFUSED
        Some(111) => t("The server refused the connection").to_string(),
        // ETIMEDOUT, EHOSTDOWN, EHOSTUNREACH
        Some(110 | 112 | 113) => t("The server didn't answer").to_string(),
        _ => text.to_string(),
    }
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

pub fn code_of(e: &anyhow::Error) -> u16 {
    e.downcast_ref::<ApiError>().map(|a| a.code).unwrap_or(0)
}

#[cfg(test)]
mod cause_tests {
    use super::plain_cause;

    #[test]
    fn system_reasons_in_plain_words() {
        assert_eq!(plain_cause("Network is unreachable (os error 101)"), "No network connection");
        assert_eq!(plain_cause("Connection refused (os error 111)"), "The server refused the connection");
        assert_eq!(plain_cause("No route to host (os error 113)"), "The server didn't answer");
        assert_eq!(plain_cause("Connection timed out (os error 110)"), "The server didn't answer");
        // Any other reason keeps its words and loses the number.
        assert_eq!(plain_cause("Connection reset by peer (os error 104)"), "Connection reset by peer");
        assert_eq!(plain_cause("certificate has expired"), "certificate has expired");
        assert_eq!(plain_cause("odd (os error x)"), "odd");
        assert_eq!(plain_cause(""), "");
    }
}
