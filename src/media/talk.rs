// SPDX-License-Identifier: GPL-3.0-only
//! Two-way talk (Talk.kt): the phone's microphone goes to the camera's speaker through go2rtc's
//! WebRTC backchannel, the same send-only audio connection Frigate's web UI opens. The signalling goes
//! through the app's own authenticated websocket to /live/webrtc/api/ws; WebRTC itself is str0m (in
//! Rust, no web view), the microphone is captured and encoded (Opus, or G.711 for cameras that only
//! take that) by GStreamer. Only the STUN servers in your go2rtc config are used; the app never
//! contacts a public STUN server by itself.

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
use crate::i18n::t;
use crate::rt;

#[derive(Clone, Debug, PartialEq)]
pub enum TalkState {
    Idle,
    Connecting,
    Talking,
    Error(String),
}

pub struct Talk {
    _guard: rt::TaskGuard,
}

/// Starts talking to `stream`; `on_state` follows the connection on the main loop.
pub fn start(stream: &str, on_state: impl Fn(TalkState) + 'static) -> Talk {
    static CRYPTO: Once = Once::new();
    CRYPTO.call_once(|| str0m::crypto::from_feature_flags().install_process_default());
    let stream = stream.to_string();
    on_state(TalkState::Connecting);
    let guard = rt::forward(
        move || {
            let (tx, rx) = async_channel::unbounded::<TalkState>();
            rt::rt().spawn(async move {
                let r = run(&stream, &tx).await;
                let _ = tx.send(match r {
                    Ok(()) => TalkState::Idle,
                    Err(e) => TalkState::Error(friendly(&e)),
                })
                .await;
            });
            rx
        },
        on_state,
    );
    Talk { _guard: guard }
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
    raw
}

/// The microphone pipeline, stopped when dropped.
struct Mic {
    pipeline: gst::Pipeline,
}

impl Drop for Mic {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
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
    let desc = format!("autoaudiosrc ! audioconvert ! audioresample ! {enc} ! appsink name=out sync=false max-buffers=50 drop=true");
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
    pipeline.set_state(gst::State::Playing).map_err(|_| anyhow!(t("Microphone permission was denied")))?;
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

/// The STUN servers from go2rtc's ice_servers ("stun:host:port").
fn stun_servers() -> Vec<String> {
    let mut out = vec![];
    for s in frigate::ice_servers() {
        let urls: Vec<String> = match s.get("urls") {
            Some(Value::String(u)) => vec![u.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            _ => vec![],
        };
        for u in urls {
            if let Some(rest) = u.strip_prefix("stun:") {
                let rest = rest.split('?').next().unwrap_or(rest);
                out.push(if rest.contains(':') && !rest.ends_with(']') { rest.to_string() } else { format!("{rest}:3478") });
            }
        }
    }
    out
}

/// Asks a STUN server how it sees our socket (RFC 5389 binding request), for a reflexive candidate.
async fn stun(sock: &UdpSocket, server: &str) -> Option<SocketAddr> {
    let addr = tokio::net::lookup_host(server).await.ok()?.find(|a| a.is_ipv4())?;
    let mut tid = [0u8; 12];
    {
        use ring::rand::SecureRandom;
        ring::rand::SystemRandom::new().fill(&mut tid).ok()?;
    }
    let mut req = vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xA4, 0x42];
    req.extend_from_slice(&tid);
    sock.send_to(&req, addr).await.ok()?;
    let mut buf = [0u8; 1500];
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        let (n, from) = tokio::time::timeout(left, sock.recv_from(&mut buf)).await.ok()?.ok()?;
        if from != addr || n < 20 || buf[0..2] != [0x01, 0x01] || buf[8..20] != tid {
            continue;
        }
        let mut i = 20;
        while i + 4 <= n {
            let ty = u16::from_be_bytes([buf[i], buf[i + 1]]);
            let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
            let v = &buf[i + 4..(i + 4 + len).min(n)];
            if ty == 0x0020 && v.len() >= 8 && v[1] == 0x01 {
                let port = u16::from_be_bytes([v[2], v[3]]) ^ 0x2112;
                let ip = [v[4] ^ 0x21, v[5] ^ 0x12, v[6] ^ 0xA4, v[7] ^ 0x42];
                return Some(SocketAddr::from((ip, port)));
            }
            i += 4 + len.div_ceil(4) * 4;
        }
        return None;
    }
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
    let sock = UdpSocket::bind(SocketAddr::new(ip, 0)).await?;
    let local = sock.local_addr()?;
    rtc.add_local_candidate(Candidate::host(local, "udp")?);
    for s in stun_servers() {
        if let Some(mapped) = stun(&sock, &s).await {
            if mapped != local {
                if let Ok(c) = Candidate::server_reflexive(mapped, local, "udp") {
                    rtc.add_local_candidate(c);
                }
            }
            break;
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
                Output::Transmit(v) => {
                    let _ = sock.send_to(&v.contents, v.destination).await;
                }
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
                if let Ok(contents) = buf[..n].try_into() {
                    rtc.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents }))?;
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
