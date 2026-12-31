// SPDX-License-Identifier: GPL-3.0-only
//! Two-way talk (Talk.kt): the phone's microphone goes to the camera's speaker through go2rtc's
//! WebRTC backchannel, the same send-only audio connection Frigate's web UI opens. The signalling goes
//! through the app's own authenticated websocket to /live/webrtc/api/ws; WebRTC itself is str0m (in
//! Rust, no web view), the microphone is captured and encoded (Opus, or G.711 for cameras that only
//! take that) by GStreamer. Only the STUN and TURN servers in your go2rtc config are used; the app
//! never contacts a public STUN server by itself.

use std::net::{IpAddr, SocketAddr};
use std::sync::Once;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use gst::prelude::*;
use serde_json::{Value, json};
use str0m::change::SdpAnswer;
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};
use tokio::net::UdpSocket;

use crate::api::{J, api, enc, frigate, ws};
use crate::media::turn;
use crate::i18n::t;
use crate::rt;

#[derive(Clone, Debug, PartialEq)]
pub enum TalkState {
    Idle,
    Connecting,
    Talking,
    Error(String),
}

/// Ends when dropped: the connection, and the microphone with it.
pub struct Talk {
    _talks: rt::TaskGuard,
    _states: rt::TaskGuard,
}

static CRYPTO: Once = Once::new();

/// Starts talking to `stream`; `on_state` follows the connection on the main loop.
pub fn start(stream: &str, on_state: impl Fn(TalkState) + 'static) -> Talk {
    CRYPTO.call_once(|| str0m::crypto::from_feature_flags().install_process_default());
    let stream = stream.to_string();
    on_state(TalkState::Connecting);
    let (talks, rx) = begin(stream);
    Talk { _talks: talks, _states: rt::forward(move || rx, on_state) }
}

/// Talks until the connection ends or the guard goes.
fn begin(stream: String) -> (rt::TaskGuard, async_channel::Receiver<TalkState>) {
    let (tx, rx) = async_channel::unbounded::<TalkState>();
    let talks = rt::rt().spawn(async move {
        let r = run(&stream, &tx).await;
        let _ = tx.send(match r {
            Ok(()) => TalkState::Idle,
            Err(e) => TalkState::Error(friendly(&e)),
        })
        .await;
    });
    (rt::TaskGuard::from_handle(talks), rx)
}

fn friendly(e: &anyhow::Error) -> String {
    if let Some(w) = e.downcast_ref::<ws::WsError>() {
        return match w.code {
            401 | 403 => t("Login rejected").into(),
            404 => t("Stream not found").into(),
            _ => t("Connection failed").into(),
        };
    }
    let raw = format!("{e:#}");
    let l = raw.to_lowercase();
    if l.contains("backchannel") || l.contains("codecs not matched") || l.contains("sendonly") {
        return t("This camera doesn't accept audio from Frigate (no backchannel)").into();
    }
    crate::plain::cause(&raw)
}

/// The microphone pipeline, stopped when dropped.
struct Mic {
    pipeline: gst::Pipeline,
}

impl Drop for Mic {
    fn drop(&mut self) {
        super::mic::finish(&self.pipeline, false);
    }
}

/// Captures the microphone as 20 ms frames of `codec`, handed to `tx`.
fn mic(codec: Codec, tx: tokio::sync::mpsc::Sender<Vec<u8>>) -> Result<Mic> {
    crate::media::live::init();
    let enc = match codec {
        Codec::Opus => "audio/x-raw,rate=48000,channels=1 ! audiobuffersplit output-buffer-duration=1/50 ! opusenc frame-size=20 bitrate=32000 audio-type=voice",
        Codec::PCMA => "audio/x-raw,rate=8000,channels=1,format=S16LE ! audiobuffersplit output-buffer-duration=1/50 ! alawenc",
        _ => "audio/x-raw,rate=8000,channels=1,format=S16LE ! audiobuffersplit output-buffer-duration=1/50 ! mulawenc",
    };
    #[cfg(test)]
    let source = Some("audiotestsrc is-live=true");
    #[cfg(not(test))]
    let source = super::mic::source();
    let source = source.ok_or_else(|| anyhow!(t("The microphone couldn't be started. Another app may be using it.")))?;
    let desc = format!("{source} ! audioconvert ! audioresample ! {enc} ! appsink name=out sync=false max-buffers=50 drop=true");
    let pipeline = gst::parse::launch(&desc)?.downcast::<gst::Pipeline>().map_err(|_| anyhow!("pipeline"))?;
    let sink = pipeline.by_name("out").ok_or_else(|| anyhow!("appsink"))?.downcast::<gst_app::AppSink>().map_err(|_| anyhow!("appsink"))?;
    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                if let Some(b) = sample.buffer() {
                    if let Ok(m) = b.map_readable() {
                        let _ = tx.try_send(m.as_slice().to_vec());
                    }
                }
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    pipeline.set_state(gst::State::Playing).map_err(|_| anyhow!(t("The microphone couldn't be started. Another app may be using it.")))?;
    Ok(Mic { pipeline })
}

/// The address this phone uses to reach `host` (for the host candidate).
fn local_ip_towards(host: &str, port: u16) -> Option<IpAddr> {
    use std::net::ToSocketAddrs;
    let target = (host, port).to_socket_addrs().ok()?.next()?;
    let s = std::net::UdpSocket::bind(if target.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).ok()?;
    s.connect(target).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

fn parse_candidate(v: &str) -> Option<Candidate> {
    let s = v.trim().trim_start_matches("a=");
    Candidate::from_sdp_string(s).ok().or_else(|| Candidate::from_sdp_string(&format!("candidate:{s}")).ok())
}

async fn run(stream: &str, tx: &async_channel::Sender<TalkState>) -> Result<()> {
    let (mut r, mut w) = ws::connect(&format!("/live/webrtc/api/ws?src={}", enc(stream))).await?;
    let mut rtc: Rtc = RtcConfig::new().clear_codecs().enable_opus(true, false).enable_pcma(true, false).enable_pcmu(true, false).build(Instant::now());
    // One UDP socket for everything, with a host candidate towards the server's network.
    let base = api().base();
    let host = url::Url::parse(&base).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    let ip = local_ip_towards(&host, 443).unwrap_or(IpAddr::from([0, 0, 0, 0]));
    let sock = std::sync::Arc::new(UdpSocket::bind(SocketAddr::new(ip, 0)).await?);
    let local = sock.local_addr()?;
    // FRIGATECTRL_RELAY_ONLY=1: only the TURN relay (for checking the relay on a device).
    let relay_only = crate::test_env("FRIGATECTRL_RELAY_ONLY").is_ok();
    if !relay_only {
        rtc.add_local_candidate(Candidate::host(local, "udp")?);
    }
    // Only the STUN and TURN servers from go2rtc's config.
    let mut turn: Option<turn::Turn> = None;
    let mut reflexive = false;
    for s in turn::ice_servers(&frigate::ice_servers()) {
        if s.turn {
            if turn.is_none() {
                if let Some(t) = turn::Turn::allocate(&sock, &s).await {
                    if let Ok(c) = Candidate::relayed(t.relay, local, "udp") {
                        rtc.add_local_candidate(c);
                    }
                    if let (Some(m), false) = (t.mapped, reflexive || relay_only) {
                        if m != local {
                            if let Ok(c) = Candidate::server_reflexive(m, local, "udp") {
                                rtc.add_local_candidate(c);
                                reflexive = true;
                            }
                        }
                    }
                    turn = Some(t);
                }
            }
        } else if !reflexive && !relay_only {
            if let Some(m) = turn::binding(&sock, &s.addr).await {
                if m != local {
                    if let Ok(c) = Candidate::server_reflexive(m, local, "udp") {
                        rtc.add_local_candidate(c);
                    }
                }
                reflexive = true;
            }
        }
    }
    let mut change = rtc.sdp_api();
    let mid: Mid = change.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
    let (offer, pending) = change.apply().ok_or_else(|| anyhow!("offer"))?;
    w.text(&json!({"type": "webrtc/offer", "value": offer.to_sdp_string()}).to_string()).await?;
    let mut pending = Some(pending);
    let (mic_tx, mut mic_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(50);
    let mut mic_tx = Some(mic_tx);
    let mut microphone: Option<Mic> = None;
    let mut sending: Option<(str0m::media::Pt, u64, Frequency, u64)> = None;
    let mut buf = vec![0u8; 2000];
    let started = Instant::now();
    loop {
        // Drain everything str0m has to do, until it says how long it can wait.
        let timeout = loop {
            match rtc.poll_output()? {
                Output::Timeout(v) => break v,
                Output::Transmit(v) => match turn.as_mut() {
                    // From the relayed address: through the TURN server.
                    Some(t) if v.source == t.relay => t.send(&sock, v.destination, &v.contents).await,
                    _ => {
                        let _ = sock.send_to(&v.contents, v.destination).await;
                    }
                },
                Output::Event(e) => match e {
                    Event::Connected => {
                        let _ = tx.send(TalkState::Talking).await;
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => bail!(t("Connection to the camera was lost")),
                    Event::MediaAdded(_) => {}
                    _ => {}
                },
            }
        };
        // Once connected, the microphone starts in the codec the camera took.
        if rtc.is_connected() && microphone.is_none() {
            if let Some(writer) = rtc.writer(mid) {
                let mut best: Option<(str0m::media::Pt, Codec, u32)> = None;
                for p in writer.payload_params() {
                    let spec = p.spec();
                    let rank = match spec.codec {
                        Codec::Opus => 3,
                        Codec::PCMA => 2,
                        Codec::PCMU => 1,
                        _ => 0,
                    };
                    if rank > 0 && best.map(|b| rank > rank_of(b.1)).unwrap_or(true) {
                        best = Some((p.pt(), spec.codec, spec.clock_rate.get()));
                    }
                }
                let Some((pt, codec, clock)) = best else { bail!(t("This camera doesn't accept audio from Frigate (no backchannel)")) };
                let samples = clock as u64 / 50;
                microphone = Some(mic(codec, mic_tx.take().ok_or_else(|| anyhow!("mic"))?)?);
                sending = Some((pt, 0, Frequency::new(clock).unwrap_or(Frequency::FORTY_EIGHT_KHZ), samples));
            }
        }
        if let Some(t) = turn.as_mut() {
            t.keep_alive(&sock).await;
        }
        if !rtc.is_connected() && started.elapsed() > Duration::from_secs(25) {
            bail!(t("Connection failed"));
        }
        let wait = timeout.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
        tokio::select! {
            m = r.next() => {
                let Some(m) = m? else { bail!(t("Connection to the camera was lost")) };
                if let ws::Msg::Text(text) = m {
                    let v: Value = serde_json::from_str(&text).unwrap_or_default();
                    match v.s("type").as_deref() {
                        Some("webrtc/answer") => {
                            let sdp = v.s("value").unwrap_or_default();
                            let answer = SdpAnswer::from_sdp_string(&sdp).map_err(|e| anyhow!("{e}"))?;
                            if let Some(p) = pending.take() {
                                rtc.sdp_api().accept_answer(p, answer)?;
                            }
                        }
                        Some("webrtc/candidate") => {
                            if let Some(c) = v.s("value").as_deref().and_then(parse_candidate) {
                                rtc.add_remote_candidate(c);
                            }
                        }
                        Some("error") => bail!("{}", v.s("value").unwrap_or_default()),
                        _ => {}
                    }
                }
            }
            c = w.wait_ctl() => {
                if let Some((op, p)) = c { w.send_ctl(op, &p).await?; }
            }
            got = sock.recv_from(&mut buf) => {
                let (n, source) = got?;
                match turn.as_mut() {
                    Some(t) if source == t.server => {
                        if let Some((peer, data)) = t.receive(&buf[..n]) {
                            let relay = t.relay;
                            if let Ok(contents) = data.as_slice().try_into() {
                                rtc.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source: peer, destination: relay, contents }))?;
                            }
                        }
                    }
                    _ => {
                        if let Ok(contents) = buf[..n].try_into() {
                            rtc.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents }))?;
                        }
                    }
                }
            }
            frame = mic_rx.recv(), if microphone.is_some() => {
                if let (Some(data), Some((pt, ts, freq, step))) = (frame, sending.as_mut()) {
                    if let Some(writer) = rtc.writer(mid) {
                        writer.write(*pt, Instant::now(), MediaTime::new(*ts, *freq), data)?;
                    }
                    *ts += *step;
                }
            }
            _ = tokio::time::sleep(wait) => {
                rtc.handle_input(Input::Timeout(Instant::now()))?;
            }
        }
    }
}

fn rank_of(c: Codec) -> i32 {
    match c {
        Codec::Opus => 3,
        Codec::PCMA => 2,
        Codec::PCMU => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

    use base64::Engine;
    use str0m::change::SdpOffer;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// A stand-in camera behind go2rtc: how many pieces of sound it heard, and whether the caller has hung up.
    async fn camera(l: tokio::net::TcpListener, heard: Arc<AtomicU32>, hung_up: Arc<AtomicBool>) {
        let (mut c, _) = l.accept().await.unwrap();
        let mut head = vec![];
        while !head.ends_with(b"\r\n\r\n") {
            head.push(c.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head).unwrap();
        assert!(head.starts_with("GET /live/webrtc/api/ws?src=door "), "{head}");
        let key = head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))).unwrap().1;
        let accept = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
        let accept = base64::engine::general_purpose::STANDARD.encode(accept.as_ref());
        c.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).await.unwrap();
        // The offer: one masked message.
        let h = [c.read_u8().await.unwrap(), c.read_u8().await.unwrap()];
        let n = match h[1] & 0x7f {
            126 => c.read_u16().await.unwrap() as usize,
            n => n as usize,
        };
        let mut b = vec![0u8; n + 4];
        c.read_exact(&mut b).await.unwrap();
        let text: Vec<u8> = b[4..].iter().enumerate().map(|(i, x)| x ^ b[i % 4]).collect();
        let offer = serde_json::from_slice::<Value>(&text).unwrap().s("value").unwrap();
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = sock.local_addr().unwrap();
        let mut rtc = RtcConfig::new().clear_codecs().enable_opus(true, false).build(Instant::now());
        rtc.add_local_candidate(Candidate::host(at, "udp").unwrap());
        let answer = rtc.sdp_api().accept_offer(SdpOffer::from_sdp_string(&offer).unwrap()).unwrap();
        let answer = json!({"type": "webrtc/answer", "value": answer.to_sdp_string()}).to_string();
        let mut m = vec![0x81, 126];
        m.extend((answer.len() as u16).to_be_bytes());
        m.extend(answer.as_bytes());
        c.write_all(&m).await.unwrap();
        let (mut buf, mut end) = (vec![0u8; 2000], [0u8; 64]);
        loop {
            let until = match rtc.poll_output().unwrap() {
                Output::Timeout(t) => t,
                Output::Transmit(t) => {
                    let _ = sock.send_to(&t.contents, t.destination).await;
                    continue;
                }
                Output::Event(e) => {
                    if let Event::MediaData(_) = e {
                        heard.fetch_add(1, SeqCst);
                    }
                    continue;
                }
            };
            tokio::select! {
                got = sock.recv_from(&mut buf) => {
                    let (n, source) = got.unwrap();
                    if let Ok(contents) = buf[..n].try_into() {
                        rtc.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: at, contents })).unwrap();
                    }
                }
                n = c.read(&mut end), if !hung_up.load(SeqCst) => hung_up.store(matches!(n, Ok(0) | Err(_)), SeqCst),
                _ = tokio::time::sleep(until.saturating_duration_since(Instant::now()).max(Duration::from_millis(1))) => rtc.handle_input(Input::Timeout(Instant::now())).unwrap(),
            }
        }
    }

    /// Within a wide limit (a busy phone takes its time).
    fn wait(what: &str, ok: impl Fn() -> bool) {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(60), "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn the_camera_hears_nothing_more_once_the_talk_ends() {
        CRYPTO.call_once(|| str0m::crypto::from_feature_flags().install_process_default());
        let (heard, hung_up) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let l = rt::rt().block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        api().reload(&format!("http://{}", l.local_addr().unwrap()), "", "", "", "", true);
        let _camera = rt::TaskGuard::from_handle(rt::rt().spawn(camera(l, heard.clone(), hung_up.clone())));
        let (talk, _states) = begin("door".into());
        wait("no sound came", || heard.load(SeqCst) > 25);
        drop(talk);
        wait("the connection is still open", || hung_up.load(SeqCst));
        // (What was under way still arrives.)
        std::thread::sleep(Duration::from_secs(1));
        let n = heard.load(SeqCst);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(heard.load(SeqCst), n);
    }
}
