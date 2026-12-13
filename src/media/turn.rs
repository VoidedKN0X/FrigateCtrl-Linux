// SPDX-License-Identifier: GPL-3.0-only
//! A small STUN/TURN client (RFC 5389, RFC 5766) for two-way talk: a server-reflexive address from a
//! STUN server, and a relayed address from a TURN server (over UDP, with the long-term credentials
//! from go2rtc's ice_servers) for when the phone can't reach the camera's go2rtc directly. Only the
//! servers in your go2rtc config are ever contacted.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use md5::{Digest, Md5};
use serde_json::Value;
use tokio::net::UdpSocket;

const COOKIE: u32 = 0x2112_A442;

pub const BINDING: u16 = 0x0001;
const ALLOCATE: u16 = 0x0003;
const REFRESH: u16 = 0x0004;
const SEND: u16 = 0x0016;
const DATA: u16 = 0x0017;
const CREATE_PERMISSION: u16 = 0x0008;

const A_USERNAME: u16 = 0x0006;
const A_MESSAGE_INTEGRITY: u16 = 0x0008;
const A_ERROR_CODE: u16 = 0x0009;
const A_LIFETIME: u16 = 0x000D;
const A_XOR_PEER: u16 = 0x0012;
const A_DATA: u16 = 0x0013;
const A_REALM: u16 = 0x0014;
const A_NONCE: u16 = 0x0015;
const A_XOR_RELAYED: u16 = 0x0016;
const A_REQUESTED_TRANSPORT: u16 = 0x0019;
const A_XOR_MAPPED: u16 = 0x0020;

/// An ICE server from go2rtc's config.
#[derive(Clone, Debug)]
pub struct IceServer {
    pub turn: bool,
    pub addr: String,
    pub username: String,
    pub credential: String,
}

/// STUN and TURN (UDP) servers from go2rtc's `webrtc: ice_servers:`.
pub fn ice_servers(list: &[Value]) -> Vec<IceServer> {
    let mut out = vec![];
    for s in list {
        let urls: Vec<String> = match s.get("urls") {
            Some(Value::String(u)) => vec![u.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            _ => vec![],
        };
        let username = s.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let credential = s.get("credential").and_then(|v| v.as_str()).unwrap_or("").to_string();
        for u in urls {
            let (turn, rest) = if let Some(r) = u.strip_prefix("stun:") {
                (false, r)
            } else if let Some(r) = u.strip_prefix("turn:") {
                (true, r)
            } else {
                continue;
            };
            let (hostport, query) = rest.split_once('?').unwrap_or((rest, ""));
            // TURN over TCP or TLS isn't spoken here; UDP is go2rtc's default.
            if query.contains("transport=tcp") {
                continue;
            }
            let addr = if hostport.rsplit_once(':').map(|(_, p)| p.parse::<u16>().is_ok()).unwrap_or(false) && !hostport.ends_with(']') { hostport.to_string() } else { format!("{hostport}:3478") };
            out.push(IceServer { turn, addr, username: username.clone(), credential: credential.clone() });
        }
    }
    out
}

fn tid() -> [u8; 12] {
    use ring::rand::SecureRandom;
    let mut t = [0u8; 12];
    ring::rand::SystemRandom::new().fill(&mut t).ok();
    t
}

fn pad(n: usize) -> usize {
    n.div_ceil(4) * 4
}

/// A STUN message; with `key` it ends with MESSAGE-INTEGRITY.
fn message(ty: u16, t: &[u8; 12], attrs: &[(u16, Vec<u8>)], key: Option<&[u8]>) -> Vec<u8> {
    let mut body = Vec::new();
    for (a, v) in attrs {
        body.extend_from_slice(&a.to_be_bytes());
        body.extend_from_slice(&(v.len() as u16).to_be_bytes());
        body.extend_from_slice(v);
        body.resize(body.len() + pad(v.len()) - v.len(), 0);
    }
    let mut m = Vec::with_capacity(20 + body.len() + 24);
    m.extend_from_slice(&ty.to_be_bytes());
    let len = body.len() + if key.is_some() { 24 } else { 0 };
    m.extend_from_slice(&(len as u16).to_be_bytes());
    m.extend_from_slice(&COOKIE.to_be_bytes());
    m.extend_from_slice(t);
    m.extend_from_slice(&body);
    if let Some(k) = key {
        let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, k);
        let tag = ring::hmac::sign(&k, &m);
        m.extend_from_slice(&A_MESSAGE_INTEGRITY.to_be_bytes());
        m.extend_from_slice(&20u16.to_be_bytes());
        m.extend_from_slice(tag.as_ref());
    }
    m
}

pub struct Parsed<'a> {
    pub ty: u16,
    pub tid: [u8; 12],
    pub attrs: Vec<(u16, &'a [u8])>,
}

/// A STUN message, or None for anything else (RTP, DTLS).
pub fn parse(b: &[u8]) -> Option<Parsed<'_>> {
    if b.len() < 20 || b[0] & 0xC0 != 0 || u32::from_be_bytes([b[4], b[5], b[6], b[7]]) != COOKIE {
        return None;
    }
    let ty = u16::from_be_bytes([b[0], b[1]]);
    let len = u16::from_be_bytes([b[2], b[3]]) as usize;
    if 20 + len > b.len() {
        return None;
    }
    let mut t = [0u8; 12];
    t.copy_from_slice(&b[8..20]);
    let mut attrs = vec![];
    let mut i = 20;
    while i + 4 <= 20 + len {
        let a = u16::from_be_bytes([b[i], b[i + 1]]);
        let l = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if i + 4 + l > b.len() {
            break;
        }
        attrs.push((a, &b[i + 4..i + 4 + l]));
        i += 4 + pad(l);
    }
    Some(Parsed { ty, tid: t, attrs })
}

impl Parsed<'_> {
    fn attr(&self, a: u16) -> Option<&[u8]> {
        self.attrs.iter().find(|x| x.0 == a).map(|x| x.1)
    }
    fn error(&self) -> Option<u16> {
        self.attr(A_ERROR_CODE).filter(|v| v.len() >= 4).map(|v| v[2] as u16 * 100 + v[3] as u16)
    }
    fn text(&self, a: u16) -> Option<String> {
        self.attr(a).map(|v| String::from_utf8_lossy(v).to_string())
    }
}

fn xor_addr(v: &[u8], t: &[u8; 12]) -> Option<SocketAddr> {
    if v.len() < 8 {
        return None;
    }
    let port = u16::from_be_bytes([v[2], v[3]]) ^ (COOKIE >> 16) as u16;
    let c = COOKIE.to_be_bytes();
    match v[1] {
        1 => Some(SocketAddr::from(([v[4] ^ c[0], v[5] ^ c[1], v[6] ^ c[2], v[7] ^ c[3]], port))),
        2 if v.len() >= 20 => {
            let mut ip = [0u8; 16];
            let key: Vec<u8> = c.iter().chain(t.iter()).copied().collect();
            for i in 0..16 {
                ip[i] = v[4 + i] ^ key[i];
            }
            Some(SocketAddr::from((ip, port)))
        }
        _ => None,
    }
}

fn enc_xor_addr(a: SocketAddr, t: &[u8; 12]) -> Vec<u8> {
    let c = COOKIE.to_be_bytes();
    let mut v = vec![0u8, if a.is_ipv4() { 1 } else { 2 }];
    v.extend_from_slice(&(a.port() ^ (COOKIE >> 16) as u16).to_be_bytes());
    match a.ip() {
        IpAddr::V4(ip) => v.extend(ip.octets().iter().zip(c.iter()).map(|(x, y)| x ^ y)),
        IpAddr::V6(ip) => {
            let key: Vec<u8> = c.iter().chain(t.iter()).copied().collect();
            v.extend(ip.octets().iter().zip(key.iter()).map(|(x, y)| x ^ y));
        }
    }
    v
}

/// Sends `req` and waits for the answer with the same transaction from `server`.
async fn transact(sock: &UdpSocket, server: SocketAddr, req: &[u8], t: &[u8; 12]) -> Option<Vec<u8>> {
    let mut buf = [0u8; 1500];
    for attempt in 0..3 {
        sock.send_to(req, server).await.ok()?;
        let deadline = Instant::now() + Duration::from_millis(500 << attempt);
        loop {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else { break };
            let Ok(Ok((n, from))) = tokio::time::timeout(left, sock.recv_from(&mut buf)).await else { break };
            if from == server && parse(&buf[..n]).map(|p| &p.tid == t).unwrap_or(false) {
                return Some(buf[..n].to_vec());
            }
        }
    }
    None
}

async fn resolve(addr: &str) -> Option<SocketAddr> {
    tokio::net::lookup_host(addr).await.ok()?.find(|a| a.is_ipv4())
}

/// How a STUN server sees our socket (for a server-reflexive candidate).
pub async fn binding(sock: &UdpSocket, server: &str) -> Option<SocketAddr> {
    let addr = resolve(server).await?;
    let t = tid();
    let resp = transact(sock, addr, &message(BINDING, &t, &[], None), &t).await?;
    let p = parse(&resp)?;
    xor_addr(p.attr(A_XOR_MAPPED)?, &p.tid)
}

/// A TURN allocation: the relayed address and what's needed to use and keep it.
pub struct Turn {
    sock: std::sync::Arc<UdpSocket>,
    pub server: SocketAddr,
    pub relay: SocketAddr,
    pub mapped: Option<SocketAddr>,
    username: String,
    realm: String,
    nonce: String,
    key: Vec<u8>,
    lifetime: u32,
    refreshed: Instant,
    permitted: HashSet<IpAddr>,
}

impl Turn {
    /// Allocates a relayed address on a TURN server (UDP, long-term credentials).
    pub async fn allocate(shared: &std::sync::Arc<UdpSocket>, s: &IceServer) -> Option<Turn> {
        let sock: &UdpSocket = shared;
        let server = resolve(&s.addr).await?;
        let transport = vec![17u8, 0, 0, 0];
        let t = tid();
        let first = transact(sock, server, &message(ALLOCATE, &t, &[(A_REQUESTED_TRANSPORT, transport.clone())], None), &t).await?;
        let p = parse(&first)?;
        let (realm, nonce) = if p.ty == 0x0103 {
            // A server without authentication.
            (String::new(), String::new())
        } else {
            (p.text(A_REALM)?, p.text(A_NONCE)?)
        };
        let key = Md5::digest(format!("{}:{realm}:{}", s.username, s.credential).as_bytes()).to_vec();
        let mut turn = Turn { sock: shared.clone(), server, relay: server, mapped: None, username: s.username.clone(), realm, nonce, key, lifetime: 600, refreshed: Instant::now(), permitted: HashSet::new() };
        let resp = if p.ty == 0x0103 {
            first
        } else {
            let t = tid();
            let req = message(ALLOCATE, &t, &[(A_REQUESTED_TRANSPORT, transport)].into_iter().chain(turn.auth()).collect::<Vec<_>>(), Some(&turn.key));
            transact(sock, server, &req, &t).await?
        };
        let p = parse(&resp)?;
        if p.ty != 0x0103 {
            tracing::info!("turn allocate refused: {:?}", p.error());
            return None;
        }
        turn.relay = xor_addr(p.attr(A_XOR_RELAYED)?, &p.tid)?;
        turn.mapped = p.attr(A_XOR_MAPPED).and_then(|v| xor_addr(v, &p.tid));
        turn.lifetime = p.attr(A_LIFETIME).filter(|v| v.len() == 4).map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]])).unwrap_or(600);
        Some(turn)
    }

    fn auth(&self) -> Vec<(u16, Vec<u8>)> {
        if self.realm.is_empty() {
            return vec![];
        }
        vec![(A_USERNAME, self.username.as_bytes().to_vec()), (A_REALM, self.realm.as_bytes().to_vec()), (A_NONCE, self.nonce.as_bytes().to_vec())]
    }

    fn key(&self) -> Option<&[u8]> {
        (!self.realm.is_empty()).then_some(self.key.as_slice())
    }

    /// Wraps a packet for `peer` in a Send indication (asking for a permission first when new).
    pub async fn send(&mut self, sock: &UdpSocket, peer: SocketAddr, data: &[u8]) {
        if self.permitted.insert(peer.ip()) {
            let t = tid();
            let req = message(CREATE_PERMISSION, &t, &[(A_XOR_PEER, enc_xor_addr(peer, &t))].into_iter().chain(self.auth()).collect::<Vec<_>>(), self.key());
            let _ = sock.send_to(&req, self.server).await;
        }
        let t = tid();
        let ind = message(SEND, &t, &[(A_XOR_PEER, enc_xor_addr(peer, &t)), (A_DATA, data.to_vec())], None);
        let _ = sock.send_to(&ind, self.server).await;
    }

    /// Something from the TURN server: a relayed packet (peer, data), or a control answer handled here.
    pub fn receive(&mut self, b: &[u8]) -> Option<(SocketAddr, Vec<u8>)> {
        let p = parse(b)?;
        if p.ty == DATA {
            let peer = xor_addr(p.attr(A_XOR_PEER)?, &p.tid)?;
            return Some((peer, p.attr(A_DATA)?.to_vec()));
        }
        // A stale nonce: the next request uses the new one, and permissions are asked again.
        if p.error() == Some(438) {
            if let Some(n) = p.text(A_NONCE) {
                self.nonce = n;
                self.permitted.clear();
            }
        }
        None
    }

    /// Keeps the allocation alive (a minute before it would run out) and permissions fresh.
    pub async fn keep_alive(&mut self, sock: &UdpSocket) {
        if self.refreshed.elapsed() < Duration::from_secs(self.lifetime.saturating_sub(60).max(30) as u64) {
            return;
        }
        self.refreshed = Instant::now();
        let t = tid();
        let req = message(REFRESH, &t, &[(A_LIFETIME, self.lifetime.to_be_bytes().to_vec())].into_iter().chain(self.auth()).collect::<Vec<_>>(), self.key());
        let _ = sock.send_to(&req, self.server).await;
        // Permissions last five minutes: asked again on the next packet.
        self.permitted.clear();
    }
}

impl Drop for Turn {
    /// Gives the allocation back when talk ends.
    fn drop(&mut self) {
        let t = tid();
        let req = message(REFRESH, &t, &[(A_LIFETIME, 0u32.to_be_bytes().to_vec())].into_iter().chain(self.auth()).collect::<Vec<_>>(), self.key());
        let _ = self.sock.try_send_to(&req, self.server);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xor_round_trip() {
        let t = tid();
        for a in ["192.0.2.7:3478", "[2001:db8::1]:5000"] {
            let a: SocketAddr = a.parse().unwrap();
            assert_eq!(xor_addr(&enc_xor_addr(a, &t), &t), Some(a));
        }
    }

    #[test]
    fn integrity_and_parse() {
        let t = tid();
        let m = message(ALLOCATE, &t, &[(A_REQUESTED_TRANSPORT, vec![17, 0, 0, 0]), (A_USERNAME, b"user".to_vec())], Some(b"key"));
        let p = parse(&m).unwrap();
        assert_eq!(p.ty, ALLOCATE);
        assert_eq!(p.attr(A_USERNAME), Some(&b"user"[..]));
        assert!(p.attr(A_MESSAGE_INTEGRITY).is_some());
        assert_eq!(m.len() % 4, 0);
    }

    #[test]
    fn servers_from_config() {
        let v: Vec<Value> = serde_json::from_str(r#"[{"urls":["stun:stun.example.org:19302"]},{"urls":"turn:turn.example.org","username":"u","credential":"p"},{"urls":["turn:x.example?transport=tcp"]}]"#).unwrap();
        let s = ice_servers(&v);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].addr, "stun.example.org:19302");
        assert!(s[1].turn && s[1].addr == "turn.example.org:3478" && s[1].username == "u");
    }
}
