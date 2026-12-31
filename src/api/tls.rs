// SPDX-License-Identifier: GPL-3.0-only
//! Trust-on-first-use for servers with a self-signed certificate (Tls.kt): the person confirms the
//! certificate's SHA-256 fingerprint once, and from then on only that exact certificate (or one the
//! normal checks accept anyway) is accepted. Only ever used for the person's own Frigate server.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

pub fn sha256(der: &[u8]) -> String {
    hex::encode(ring::digest::digest(&ring::digest::SHA256, der).as_ref())
}

/// "ab12cd…" → "AB:12:CD:EF 01:…" for showing to people. (Compared by eye: in groups of four, so that a line never ends
/// inside one.)
pub fn pretty(hex: &str) -> String {
    let four = |c: &[u8]| c.chunks(2).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join(":");
    hex.to_uppercase().as_bytes().chunks(8).map(four).collect::<Vec<_>>().join(" ")
}

#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn roots() -> Arc<rustls::RootCertStore> {
    let mut r = rustls::RootCertStore::empty();
    r.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(r)
}

/// Accepts a chain whose leaf matches the pin; otherwise the normal checks. Flags a mismatch.
#[derive(Debug)]
struct Pinned {
    pin: String,
    normal: Arc<rustls::client::WebPkiServerVerifier>,
    changed: Arc<AtomicBool>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, intermediates: &[CertificateDer<'_>], server_name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if !self.pin.is_empty() && sha256(end_entity).eq_ignore_ascii_case(&self.pin) {
            return Ok(ServerCertVerified::assertion());
        }
        match self.normal.verify_server_cert(end_entity, intermediates, server_name, ocsp, now) {
            Ok(v) => Ok(v),
            Err(e) => {
                if !self.pin.is_empty() {
                    self.changed.store(true, Ordering::SeqCst);
                    // The window asks to trust it again (event-driven, nothing polls).
                    gtk::glib::MainContext::default().invoke(crate::ui::window::cert_changed);
                    return Err(rustls::Error::General(crate::i18n::t("The server's certificate changed since you trusted it").into()));
                }
                Err(e)
            }
        }
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.normal.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.normal.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.normal.supported_verify_schemes()
    }
}

/// The TLS setup for the person's own server: normal checks, plus the pinned certificate if any.
pub fn client_config(pin: &str, changed: Arc<AtomicBool>) -> rustls::ClientConfig {
    let normal = rustls::client::WebPkiServerVerifier::builder_with_provider(roots(), provider()).build().expect("webpki verifier");
    let v = Pinned { pin: pin.to_string(), normal, changed };
    rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("tls versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(v))
        .with_no_client_auth()
}

/// Only records what the server presents; the handshake is then abandoned.
#[derive(Debug)]
struct Capture(std::sync::Mutex<Option<Vec<u8>>>, Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for Capture {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        *self.0.lock().unwrap() = Some(end_entity.to_vec());
        // Never continue: no HTTP request (no cookie or password) goes to an unverified server.
        Err(rustls::Error::General("captured".into()))
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.1.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.1.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

/// Connects to `base` and returns the SHA-256 of the certificate the server presents. Only the TLS
/// handshake runs: nothing is ever sent to the server.
pub async fn fetch_fingerprint(base: &str) -> Result<String> {
    let u = url::Url::parse(base)?;
    if u.scheme() != "https" {
        bail!(crate::i18n::t("Only https addresses have a certificate"));
    }
    let host = u.host_str().context("no host")?.to_string();
    let port = u.port_or_known_default().unwrap_or(443);
    tokio::task::spawn_blocking(move || -> Result<String> {
        use std::io::Write;
        let capture = Arc::new(Capture(std::sync::Mutex::new(None), provider()));
        let cfg = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(capture.clone())
            .with_no_client_auth();
        let name = ServerName::try_from(host.clone())?;
        let mut conn = rustls::ClientConnection::new(Arc::new(cfg), name)?;
        let mut sock = super::dial::connect_blocking(crate::rt::rt(), host.trim_matches(['[', ']']), port, std::time::Duration::from_secs(15))?;
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        let _ = tls.flush();
        let leaf = capture.0.lock().unwrap().take();
        match leaf {
            Some(der) => Ok(sha256(&der)),
            None => bail!(crate::i18n::t("The server didn't present a certificate")),
        }
    })
    .await?
}
