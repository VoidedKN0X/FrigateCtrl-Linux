// SPDX-License-Identifier: GPL-3.0-only
//! A small WebSocket client (RFC 6455) over the server's own HTTP client, so the pinned certificate,
//! the login cookie and the same-server rule apply to Frigate's /ws, go2rtc's live video (/live/mse)
//! and the talk signalling (/live/webrtc) exactly as to every other request.

use anyhow::{Result, anyhow, bail};
use base64::Engine;
use reqwest::Method;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};

use super::api;
use crate::i18n::f;

pub enum Msg {
    Text(String),
    Binary(Vec<u8>),
}

pub struct Reader {
    r: ReadHalf<reqwest::Upgraded>,
    /// Pongs and the closing answer go back through the writer.
    ctl: tokio::sync::mpsc::UnboundedSender<(u8, Vec<u8>)>,
}

pub struct Writer {
    w: WriteHalf<reqwest::Upgraded>,
    ctl: tokio::sync::mpsc::UnboundedReceiver<(u8, Vec<u8>)>,
}

/// Why a connection didn't open: the HTTP status when the server answered.
#[derive(Debug)]
pub struct WsError {
    pub code: u16,
}
impl std::fmt::Display for WsError {
    fn fmt(&self, fm: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fm.write_str(&f("HTTP {a0}", &[("a0", &self.code as &dyn std::fmt::Display)]))
    }
}
impl std::error::Error for WsError {}

fn random(n: usize) -> Vec<u8> {
    use ring::rand::SecureRandom;
    let mut b = vec![0u8; n];
    ring::rand::SystemRandom::new().fill(&mut b).ok();
    b
}

/// Opens a websocket to `path` on the server.
pub async fn connect(path: &str) -> Result<(Reader, Writer)> {
    let a = api();
    let url = a.url(path);
    let key = base64::engine::general_purpose::STANDARD.encode(random(16));
    let headers = [
        ("Connection", "Upgrade".to_string()),
        ("Upgrade", "websocket".to_string()),
        ("Sec-WebSocket-Version", "13".to_string()),
        ("Sec-WebSocket-Key", key.clone()),
    ];
    // Websockets need a client without a read timeout: build one for this connection.
    a.check_url(&url)?;
    let mut tried = false;
    let who = a.who();
    let resp = loop {
        let mut rb = a.authed(a.stream_client()?.request(Method::GET, &url));
        for (k, v) in &headers {
            rb = rb.header(*k, v);
        }
        let resp = rb.send().await.map_err(|e| anyhow!(a.describe(&e)))?;
        a.take_token(&who, &resp).await;
        if resp.status().as_u16() == 401 && !tried {
            tried = true;
            // One fresh login, like every other request.
            if a.send(Method::GET, &a.url("/api/profile"), None, &[]).await.map(|r| r.status().is_success()).unwrap_or(false) {
                continue;
            }
        }
        break resp;
    };
    if resp.status().as_u16() != 101 {
        return Err(WsError { code: resp.status().as_u16() }.into());
    }
    let expect = {
        let d = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
        base64::engine::general_purpose::STANDARD.encode(d.as_ref())
    };
    let accept = resp.headers().get("sec-websocket-accept").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if accept != expect {
        bail!("bad websocket handshake");
    }
    let up = resp.upgrade().await?;
    let (r, w) = tokio::io::split(up);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    Ok((Reader { r, ctl: tx }, Writer { w, ctl: rx }))
}

/// At most this much in one message (live video fragments are far smaller).
const MAX_MSG: usize = 32 * 1024 * 1024;

impl Reader {
    /// The next text or binary message; None when the connection closed.
    pub async fn next(&mut self) -> Result<Option<Msg>> {
        let mut data: Vec<u8> = Vec::new();
        let mut kind = 0u8;
        loop {
            let mut h = [0u8; 2];
            if self.r.read_exact(&mut h).await.is_err() {
                return Ok(None);
            }
            let fin = h[0] & 0x80 != 0;
            let op = h[0] & 0x0f;
            let masked = h[1] & 0x80 != 0;
            let mut len = (h[1] & 0x7f) as u64;
            if len == 126 {
                let mut b = [0u8; 2];
                self.r.read_exact(&mut b).await?;
                len = u16::from_be_bytes(b) as u64;
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.r.read_exact(&mut b).await?;
                len = u64::from_be_bytes(b);
            }
            if len as usize > MAX_MSG || data.len() + len as usize > MAX_MSG {
                bail!("websocket message too large");
            }
            let mut mask = [0u8; 4];
            if masked {
                self.r.read_exact(&mut mask).await?;
            }
            let mut payload = vec![0u8; len as usize];
            self.r.read_exact(&mut payload).await?;
            if masked {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i % 4];
                }
            }
            match op {
                0x8 => {
                    let _ = self.ctl.send((0x8, payload.get(..2).map(|x| x.to_vec()).unwrap_or_default()));
                    return Ok(None);
                }
                0x9 => {
                    let _ = self.ctl.send((0xA, payload));
                    continue;
                }
                0xA => continue,
                0x0 => data.extend_from_slice(&payload),
                1 | 2 => {
                    kind = op;
                    data = payload;
                }
                _ => continue,
            }
            if fin {
                return Ok(Some(if kind == 1 { Msg::Text(String::from_utf8_lossy(&data).into_owned()) } else { Msg::Binary(data) }));
            }
        }
    }
}

impl Writer {
    async fn frame(&mut self, op: u8, payload: &[u8]) -> Result<()> {
        let mut out = Vec::with_capacity(payload.len() + 14);
        out.push(0x80 | op);
        let n = payload.len();
        if n < 126 {
            out.push(0x80 | n as u8);
        } else if n < 65536 {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
        let mask = random(4);
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.w.write_all(&out).await?;
        self.w.flush().await?;
        Ok(())
    }

    /// Answers pings and closes waiting from the reader.
    pub async fn pump(&mut self) -> Result<()> {
        while let Ok((op, p)) = self.ctl.try_recv() {
            self.frame(op, &p).await?;
        }
        Ok(())
    }

    pub async fn text(&mut self, s: &str) -> Result<()> {
        self.pump().await?;
        self.frame(0x1, s.as_bytes()).await
    }

    pub async fn ping(&mut self) -> Result<()> {
        self.pump().await?;
        self.frame(0x9, b"").await
    }

    pub async fn close(&mut self) {
        let _ = self.frame(0x8, &1000u16.to_be_bytes()).await;
        let _ = self.w.shutdown().await;
    }

    /// Waits for the reader to have something to send back (a pong); for select loops.
    pub async fn wait_ctl(&mut self) -> Option<(u8, Vec<u8>)> {
        self.ctl.recv().await
    }

    pub async fn send_ctl(&mut self, op: u8, p: &[u8]) -> Result<()> {
        self.frame(op, p).await
    }
}
