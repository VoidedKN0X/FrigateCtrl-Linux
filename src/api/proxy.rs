// SPDX-License-Identifier: GPL-3.0-only
//! A tiny HTTP server on 127.0.0.1 that hands recordings, clips, exports and preview clips from the
//! Frigate server to GStreamer. GStreamer's own HTTP client would need the login cookie and couldn't
//! check a pinned certificate; through here every request goes out with the app's own client, so the
//! same login, certificate and same-server rules apply. Only paths under a random secret prefix are
//! served, and only GET/HEAD to the configured server's /vod, /api, /exports and /clips paths.

use std::sync::OnceLock;

use futures_util::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::api;

struct Proxy {
    port: u16,
    secret: String,
}

static PROXY: OnceLock<Proxy> = OnceLock::new();

fn start() -> &'static Proxy {
    PROXY.get_or_init(|| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("local proxy");
        listener.set_nonblocking(true).ok();
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let secret = {
            use ring::rand::SecureRandom;
            let mut b = [0u8; 24];
            ring::rand::SystemRandom::new().fill(&mut b).ok();
            hex::encode(b)
        };
        let s2 = secret.clone();
        crate::rt::rt().spawn(async move {
            let Ok(l) = TcpListener::from_std(listener) else { return };
            loop {
                let Ok((sock, _)) = l.accept().await else { continue };
                let s = s2.clone();
                tokio::spawn(async move {
                    let _ = serve(sock, &s).await;
                });
            }
        });
        Proxy { port, secret }
    })
}

/// The local address GStreamer reads `path` (on the Frigate server) from.
pub fn local_url(path: &str) -> String {
    let p = start();
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    format!("http://127.0.0.1:{}/{}{}", p.port, p.secret, path)
}

fn allowed(path: &str) -> bool {
    !path.contains("..") && ["/vod/", "/api/", "/exports/", "/clips/"].iter().any(|p| path.starts_with(p))
}

async fn serve(mut sock: TcpStream, secret: &str) -> anyhow::Result<()> {
    loop {
        // One request at a time on a connection (GStreamer keeps it open for HLS segments).
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if sock.read(&mut b).await? == 0 {
                return Ok(());
            }
            head.push(b[0]);
            if head.len() > 16 * 1024 {
                return Ok(());
            }
        }
        let text = String::from_utf8_lossy(&head).to_string();
        let mut lines = text.split("\r\n");
        let first = lines.next().unwrap_or("");
        let mut parts = first.split(' ');
        let method = parts.next().unwrap_or("").to_string();
        let target = parts.next().unwrap_or("").to_string();
        let mut range = None;
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                if k.trim().eq_ignore_ascii_case("range") {
                    range = Some(v.trim().to_string());
                }
            }
        }
        let prefix = format!("/{secret}");
        let path = target.strip_prefix(&prefix).map(str::to_string);
        let Some(path) = path.filter(|p| allowed(p)) else {
            sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
            return Ok(());
        };
        if method != "GET" && method != "HEAD" {
            sock.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
            return Ok(());
        }
        let a = api();
        let url = a.url(&path);
        let extra: Vec<(&str, String)> = range.iter().map(|r| ("Range", r.clone())).collect();
        let m = if method == "HEAD" { reqwest::Method::HEAD } else { reqwest::Method::GET };
        let resp = match a.send(m, &url, None, &extra).await {
            Ok(r) => r,
            Err(_) => {
                sock.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
                return Ok(());
            }
        };
        let status = resp.status();
        let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
        let playlist = ctype.contains("mpegurl") || path.ends_with(".m3u8");
        let mut out = format!("HTTP/1.1 {} {}\r\nContent-Type: {ctype}\r\n", status.as_u16(), status.canonical_reason().unwrap_or(""));
        for h in ["content-range", "accept-ranges"] {
            if let Some(v) = resp.headers().get(h).and_then(|v| v.to_str().ok()) {
                out.push_str(&format!("{h}: {v}\r\n"));
            }
        }
        if playlist {
            // Absolute paths in a playlist point at the server's root: keep them under the secret prefix.
            let body = resp.text().await.unwrap_or_default();
            let base = a.base();
            let fixed: String = body
                .lines()
                .map(|l| {
                    if l.starts_with('/') {
                        format!("{prefix}{l}")
                    } else if let Some(rest) = l.strip_prefix(&base) {
                        format!("{prefix}{rest}")
                    } else if l.starts_with("#EXT-X-MAP:URI=\"/") {
                        l.replacen("URI=\"/", &format!("URI=\"{prefix}/"), 1)
                    } else {
                        l.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            out.push_str(&format!("Content-Length: {}\r\n\r\n", fixed.len()));
            sock.write_all(out.as_bytes()).await?;
            if method == "GET" {
                sock.write_all(fixed.as_bytes()).await?;
            }
            continue;
        }
        match resp.content_length() {
            Some(n) => out.push_str(&format!("Content-Length: {n}\r\n\r\n")),
            None => out.push_str("Connection: close\r\n\r\n"),
        }
        let known = resp.content_length().is_some();
        sock.write_all(out.as_bytes()).await?;
        if method == "GET" {
            let mut s = resp.bytes_stream();
            while let Some(chunk) = s.next().await {
                sock.write_all(&chunk?).await?;
            }
        }
        if !known {
            return Ok(());
        }
    }
}
