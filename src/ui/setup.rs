// SPDX-License-Identifier: GPL-3.0-only
//! Signing in to a Frigate server (SetupScreen.kt, SecurityDialogs.kt): its address, username and
//! password. A self-signed certificate is confirmed by its fingerprint and pinned, and plain http
//! only after an explicit warning; nothing is sent to the server before that.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::{self, tls};
use crate::data::session;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::util;
use crate::ui::window::Window;

/// "Trust this certificate?" with its fingerprint. `then(true)` when trusted.
pub fn cert_dialog(host: &str, fp: &str, changed: bool, intro: Option<&str>, then: impl Fn(bool) + 'static) {
    let d = adw::AlertDialog::new(Some(if changed { t("Certificate changed") } else { t("Trust this certificate?") }), None);
    let b = util::vbox(10);
    if let Some(i) = intro {
        b.append(&util::label(i, &[]));
    }
    if changed {
        b.append(&util::label(&f("{a0} now presents a different certificate from the one you trusted. Only continue if you replaced it yourself.", &[("a0", &host as &dyn std::fmt::Display)]), &["error"]));
    }
    b.append(&util::label(&f("Check that this SHA-256 fingerprint matches the certificate on {a0}:", &[("a0", &host as &dyn std::fmt::Display)]), &[]));
    let fpl = gtk::Label::new(Some(&tls::pretty(fp)));
    fpl.set_wrap(true);
    fpl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    fpl.set_selectable(true);
    fpl.set_xalign(0.0);
    fpl.add_css_class("monospace");
    fpl.add_css_class("caption");
    fpl.add_css_class("fingerprint");
    b.append(&fpl);
    b.append(&util::label(t("From now on FrigateCtrl only accepts this exact certificate from this server."), &["caption", "dim-label"]));
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Trust"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| then(r == "ok"));
    util::present(&d);
}

/// "Connect without encryption?": plain http sends the password and video unencrypted.
pub fn http_warning(host: &str, intro: Option<&str>, then: impl Fn(bool) + 'static) {
    let mut body = String::new();
    if let Some(i) = intro {
        body.push_str(i);
        body.push_str("\n\n");
    }
    body.push_str(&f("{a0} is reached over plain http. Your password, login token and camera video are sent unencrypted and can be read by anyone on the same network. Only continue on a network you trust.", &[("a0", &host as &dyn std::fmt::Display)]));
    let d = adw::AlertDialog::new(Some(t("Connect without encryption?")), Some(&body));
    d.connect_map(|d| crate::ui::util::whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Connect anyway"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| then(r == "ok"));
    util::present(&d);
}

/// The red "Not encrypted (HTTP)" badge.
pub fn not_encrypted_badge() -> gtk::Box {
    let b = util::hbox(4);
    b.add_css_class("badge-error");
    b.set_halign(gtk::Align::Start);
    let i = gtk::Image::from_icon_name("frigate-lock-open-symbolic");
    i.set_pixel_size(12);
    b.append(&i);
    b.append(&gtk::Label::new(Some(&t("Not encrypted (HTTP)").to_uppercase())));
    b
}

struct Setup {
    win: Window,
    editing: bool,
    url: gtk::Entry,
    user: gtk::Entry,
    pass: gtk::PasswordEntry,
    insecure: gtk::Switch,
    error: gtk::Box,
    error_text: gtk::Label,
    go: gtk::Button,
    busy: Cell<bool>,
    saved: session::Server,
    /// None: the keyring didn't answer (yet).
    saved_password: std::cell::RefCell<Option<String>>,
}

impl Setup {
    fn set_busy(&self, b: bool) {
        self.busy.set(b);
        self.go.set_sensitive(!b);
        self.go.set_label(if b { t("Connecting…") } else if self.editing { t("Save & reconnect") } else { t("Connect") });
    }

    fn show_error(&self, msg: &str) {
        self.error_text.set_text(msg);
        self.error.set_visible(true);
    }

    fn same_origin(a: &str, b: &str) -> bool {
        matches!((api::origin(a), api::origin(b)), (Some(x), Some(y)) if x == y)
    }

    /// The password for `base`: what was typed, or the saved one for the same server and username.
    fn password_for(&self, base: &str) -> String {
        let typed = self.pass.text().to_string();
        if !typed.is_empty() || !self.editing {
            return typed;
        }
        if Self::same_origin(&self.saved.base_url, base) && self.user.text().trim() == self.saved.username { self.saved_password.borrow().clone().unwrap_or_default() } else { String::new() }
    }

    /// The saved password would be used for `base`, but the keyring didn't say what it is.
    fn password_unread(&self, base: &str) -> bool {
        self.editing && self.pass.text().is_empty() && self.saved_password.borrow().is_none() && !self.saved.username.is_empty() && Self::same_origin(&self.saved.base_url, base) && self.user.text().trim() == self.saved.username
    }

    /// A pin the person already confirmed for this same server.
    fn saved_pin_for(&self, base: &str) -> String {
        if Self::same_origin(&self.saved.base_url, base) && self.saved.allow_insecure { self.saved.pinned_cert.clone() } else { String::new() }
    }
}

pub fn page(win: &Window, editing: bool) -> adw::NavigationPage {
    let saved = session::server();
    let col = util::vbox(0);
    util::margins(&col, 24, 20, 32);
    let wm = util::wordmark();
    wm.set_halign(gtk::Align::Start);
    wm.set_margin_bottom(28);
    col.append(&wm);
    let icon_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    icon_box.add_css_class("setup-icon");
    icon_box.set_halign(gtk::Align::Start);
    icon_box.set_valign(gtk::Align::Start);
    icon_box.set_size_request(72, 72);
    icon_box.set_vexpand(false);
    let icon = gtk::Image::from_icon_name("frigate-videocam-symbolic");
    icon.set_pixel_size(32);
    icon.set_hexpand(true);
    icon.set_valign(gtk::Align::Center);
    icon_box.append(&icon);
    col.append(&icon_box);
    let lab = util::section_label(t("FRIGATE NVR · SIGN IN"));
    lab.set_margin_top(22);
    col.append(&lab);
    let title = util::label(if editing { t("Server settings") } else { t("Welcome to FrigateCtrl") }, &["title-1"]);
    title.set_margin_top(6);
    col.append(&title);
    let intro = util::label(t("Enter the address you use to open Frigate in a browser."), &["dim-label"]);
    intro.set_margin_top(8);
    intro.set_margin_bottom(24);
    col.append(&intro);

    let card = util::card(12);
    card.add_css_class("padded-card");
    let url = gtk::Entry::builder().placeholder_text("https://192.168.0.20:8971").input_purpose(gtk::InputPurpose::Url).build();
    url.set_primary_icon_name(Some("network-server-symbolic"));
    if editing {
        url.set_text(&saved.base_url);
    }
    card.append(&util::labelled(t("Frigate URL"), &url));
    let user = gtk::Entry::new();
    user.set_primary_icon_name(Some("avatar-default-symbolic"));
    if editing {
        user.set_text(&saved.username);
    }
    let ub = util::labelled(t("Username"), &user);
    ub.append(&util::label(t("Leave empty if authentication is off (port 5000)"), &["caption", "dim-label"]));
    card.append(&ub);
    let pass = gtk::PasswordEntry::builder().show_peek_icon(true).build();
    let pb = util::labelled(t("Password"), &pass);
    let keep = util::label(t("Leave empty to keep the saved password"), &["caption", "dim-label"]);
    keep.set_visible(false);
    pb.append(&keep);
    card.append(&pb);
    let badge = not_encrypted_badge();
    badge.set_visible(url.text().trim().to_lowercase().starts_with("http://"));
    card.append(&badge);
    let b2 = badge.clone();
    url.connect_changed(move |e| b2.set_visible(e.text().trim().to_lowercase().starts_with("http://")));
    let row = util::hbox(12);
    let texts = util::vbox(2);
    texts.set_hexpand(true);
    texts.append(&util::label(t("Allow self-signed certificate"), &["heading"]));
    texts.append(&util::label(t("You confirm the certificate's fingerprint once; only that certificate is accepted"), &["caption", "dim-label"]));
    row.append(&texts);
    let insecure = gtk::Switch::new();
    insecure.set_valign(gtk::Align::Center);
    insecure.set_active(saved.allow_insecure);
    row.append(&insecure);
    card.append(&row);
    col.append(&card);

    let error = util::hbox(12);
    error.add_css_class("error-box");
    error.set_margin_top(16);
    let ei = gtk::Image::from_icon_name("dialog-error-symbolic");
    error.append(&ei);
    let error_text = util::label("", &["error"]);
    error_text.set_hexpand(true);
    error.append(&error_text);
    error.set_visible(false);
    col.append(&error);

    let go = util::button(if editing { t("Save & reconnect") } else { t("Connect") }, &["suggested-action", "big-button"]);
    go.set_margin_top(20);
    col.append(&go);
    if editing {
        let cancel = util::button(t("Cancel"), &["flat"]);
        cancel.set_margin_top(4);
        let w = win.clone();
        cancel.connect_clicked(move |_| w.pop());
        col.append(&cancel);
    }
    let s = Rc::new(Setup { win: win.clone(), editing, url: url.clone(), user, pass: pass.clone(), insecure, error, error_text, go: go.clone(), busy: Cell::new(false), saved: saved.clone(), saved_password: Default::default() });
    if editing {
        let s2 = s.clone();
        rt::spawn_local(async move {
            let p = rt::run(session::saved_password()).await;
            s2.pass.set_placeholder_text(None);
            keep.set_visible(p.as_ref().is_some_and(|p| !p.is_empty()));
            s2.saved_password.replace(p);
        });
    }
    let s2 = s.clone();
    go.connect_clicked(move |_| connect(&s2));
    let s3 = s.clone();
    pass.connect_activate(move |_| connect(&s3));
    let s4 = s.clone();
    url.connect_activate(move |_| connect(&s4));
    // For checking sign-in on a device: FRIGATECTRL_SETUP="<address>|<user>|<password>|<self-signed 0/1>".
    if let Ok(v) = crate::test_env("FRIGATECTRL_SETUP") {
        let parts: Vec<String> = v.split('|').map(str::to_string).collect();
        if parts.len() == 4 {
            s.url.set_text(&parts[0]);
            s.user.set_text(&parts[1]);
            s.pass.set_text(&parts[2]);
            s.insecure.set_active(parts[3] == "1");
            let s5 = s.clone();
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || connect(&s5));
        }
    }

    let clamp = adw::Clamp::builder().maximum_size(520).child(&col).build();
    let p = if editing { util::page(t("Server settings"), &util::scroll(&clamp)).0 } else { util::bare_page("FrigateCtrl", &util::scroll(&clamp)) };
    p.set_tag(Some(if editing { "setup-edit" } else { "setup" }));
    p
}

fn connect(s: &Rc<Setup>) {
    if s.busy.get() {
        return;
    }
    let raw = s.url.text().trim().trim_end_matches('/').to_string();
    if raw.is_empty() {
        return;
    }
    s.error.set_visible(false);
    let lower = raw.to_lowercase();
    if lower.starts_with("http://") {
        // Explicit http: always confirm, unless it's the server already confirmed.
        if s.saved.http_ack && raw.eq_ignore_ascii_case(&s.saved.base_url) {
            attempt(s, raw, String::new(), true, None);
        } else {
            http_prompt(s, raw, false);
        }
    } else if lower.starts_with("https://") {
        connect_https(s, raw, None);
    } else {
        // No scheme: https first; http only behind an explicit confirm if https can't connect.
        connect_https(s, format!("https://{raw}"), Some(format!("http://{raw}")));
    }
}

fn http_prompt(s: &Rc<Setup>, base: String, fallback: bool) {
    let host = api::host_of(&base);
    let intro = fallback.then(|| f("Couldn't connect to {a0} over https.", &[("a0", &base.trim_start_matches("http://") as &dyn std::fmt::Display)]));
    let s2 = s.clone();
    http_warning(&host, intro.as_deref(), move |ok| {
        if ok {
            attempt(&s2, base.clone(), String::new(), true, None);
        }
    });
}

fn connect_https(s: &Rc<Setup>, base: String, fallback: Option<String>) {
    if !s.insecure.is_active() {
        attempt(s, base, String::new(), false, fallback);
        return;
    }
    let pin = s.saved_pin_for(&base);
    if !pin.is_empty() {
        attempt(s, base, pin, false, fallback);
    } else {
        prompt_cert(s, base, false, fallback);
    }
}

/// Asks the person to confirm the certificate `base` presents (nothing is sent to it first).
fn prompt_cert(s: &Rc<Setup>, base: String, changed: bool, fallback: Option<String>) {
    s.set_busy(true);
    let s2 = s.clone();
    rt::spawn_local(async move {
        let b = base.clone();
        let r = rt::run(async move { tls::fetch_fingerprint(&b).await }).await;
        s2.set_busy(false);
        match r {
            Ok(fp) => {
                let s3 = s2.clone();
                let fp2 = fp.clone();
                cert_dialog(&api::host_of(&base), &fp, changed, None, move |ok| {
                    if ok {
                        attempt(&s3, base.clone(), fp2.clone(), false, None);
                    }
                });
            }
            Err(e) => {
                let tls_problem = api::is_cert_error(&e) || format!("{e:#}").to_lowercase().contains("tls");
                match fallback {
                    Some(fb) if !tls_problem => http_prompt(&s2, fb, true),
                    _ => s2.show_error(&f("Couldn't read the server's certificate: {a0}", &[("a0", &crate::plain::cause(&format!("{e:#}")) as &dyn std::fmt::Display)])),
                }
            }
        }
    });
}

/// Logs in to `base` (with a confirmed `pin` or normal checks, `http_ok` after the warning).
fn attempt(s: &Rc<Setup>, base: String, pin: String, http_ok: bool, fallback: Option<String>) {
    if s.password_unread(&base) {
        // Asked once more; nothing is sent (or saved) with an empty password in its place.
        s.set_busy(true);
        let s2 = s.clone();
        rt::spawn_local(async move {
            crate::data::guard::ask_again();
            let p = rt::run(session::saved_password()).await;
            s2.set_busy(false);
            let known = p.is_some();
            s2.saved_password.replace(p);
            if known {
                attempt(&s2, base, pin, http_ok, fallback);
            } else {
                s2.show_error(t("This phone's keyring isn't answering, so your saved password can't be read. Try again, or type it."));
            }
        });
        return;
    }
    s.set_busy(true);
    let user = s.user.text().trim().to_string();
    let password = s.password_for(&base);
    let insecure = s.insecure.is_active();
    let s2 = s.clone();
    rt::spawn_local(async move {
        let (b, u, p, pn) = (base.clone(), user.clone(), password.clone(), pin.clone());
        let r = rt::run(async move { api::login(&b, &u, &p, &pn, http_ok).await }).await;
        match r {
            Ok(token) => {
                let (b, u, p, pn) = (base.clone(), user.clone(), password.clone(), pin.clone());
                let saved = rt::run(async move { session::save_login(&b, &u, &p, &token, &pn, insecure).await }).await;
                s2.set_busy(false);
                if saved.is_none() {
                    s2.show_error(t("This couldn't be saved. Is this phone's storage full?"));
                    return;
                }
                if session::unsaved() {
                    s2.win.keep_loading();
                    util::toast(t("You're logged in, but this phone's keyring isn't answering. FrigateCtrl keeps trying to save your login."));
                }
                if s2.editing {
                    s2.win.pop();
                }
                s2.win.set_up_done();
            }
            Err(e) => {
                s2.set_busy(false);
                let cert = api::is_cert_error(&e);
                let text = format!("{e:#}");
                if e.downcast_ref::<api::ApiError>().is_some() {
                    s2.show_error(&util::err_text(&e));
                } else if insecure && !pin.is_empty() && cert {
                    // The pinned certificate no longer matches: show the new one and let the person decide.
                    prompt_cert(&s2, base, true, None);
                } else if cert {
                    s2.show_error(t("Certificate not trusted. If Frigate uses its default self-signed certificate, turn on \"Allow self-signed certificate\"."));
                } else if text.to_lowercase().contains("tls") || text.to_lowercase().contains("handshake") {
                    s2.show_error(&f("Secure connection failed ({a0}). If your server only serves plain http (e.g. port 5000), type http:// in front of the address.", &[("a0", &text as &dyn std::fmt::Display)]));
                } else if let (Some(fb), true) = (fallback, api::is_no_https(&e)) {
                    http_prompt(&s2, fb, true);
                } else {
                    s2.show_error(&crate::plain::cause(&text));
                }
            }
        }
    });
}
