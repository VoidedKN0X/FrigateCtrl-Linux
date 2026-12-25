// SPDX-License-Identifier: GPL-3.0-only
//! The live view (LiveView.kt, MseWebSocketDataSource.kt): go2rtc's fragmented MP4 read from
//! Frigate's /live/mse websocket and played by GStreamer (playbin with the camera's bytes fed in
//! through appsrc, hardware decoding where the phone has it, gtk4paintablesink on screen). Until the
//! first frame shows, the camera's snapshot is on top, so it's never black. When video doesn't come,
//! it falls back to snapshots refreshed twice a second, with a note saying why.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gdk, glib};

use crate::api::{enc, frigate, ws};
use crate::i18n::{f, t};
use crate::media::hand::Hand;
use crate::rt;
use crate::ui::{img, util};

/// What go2rtc may send: H.264/H.265 video; AAC, FLAC and Opus audio. FLAC matters: go2rtc only
/// forwards G.711 camera audio over MSE by converting it to FLAC, and only when it's listed.
const CODECS: &str = "avc1.640029,avc1.64002A,avc1.640033,avc1.4D401F,avc1.42E01E,hvc1.1.6.L153.B0,mp4a.40.2,mp4a.40.5,flac,opus";
/// No picture after this long: snapshots instead.
const NO_FRAMES_S: i64 = 15;
/// No new frame for this long while it should be playing: reconnect.
const FRAME_STALL_S: i64 = 5;
/// Unread video piling up beyond this: drop the connection and start again at the live edge.
const MAX_QUEUED: u64 = 24 * 1024 * 1024;

pub fn init() {
    let _ = gst::init();
}

/// playbin's flags: video, audio, text, soft volume, deinterlace, soft colour balance.
fn flags(audio: bool) -> u32 {
    0x1 | if audio { 0x2 } else { 0 } | 0x10 | 0x200 | 0x400
}

/// A paintable sink for GStreamer video in a gtk::Picture, with a callback per new frame.
pub fn paintable_sink(pic: &gtk::Picture, on_frame: impl Fn() + 'static) -> Option<gst::Element> {
    let sink = gst::ElementFactory::make("gtk4paintablesink").build().ok()?;
    let paintable = sink.property::<gdk::Paintable>("paintable");
    paintable.connect_invalidate_contents(move |_| on_frame());
    pic.set_paintable(Some(&paintable));
    Some(sink)
}

enum Ev {
    Fail(String),
    Data,
}

struct Inner {
    camera: String,
    stream: RefCell<String>,
    muted: Cell<bool>,
    audio: Cell<bool>,
    show_notes: bool,
    root: gtk::Overlay,
    video: gtk::Picture,
    snap: gtk::Picture,
    note: gtk::Box,
    /// The player; what it's told goes through its Hand (a sound service that hangs may not hold the window), and
    /// it stops when that goes.
    pipeline: RefCell<Option<Hand>>,
    bus_watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    feed: RefCell<Option<rt::TaskGuard>>,
    epoch: Cell<u64>,
    running: Cell<bool>,
    snapshots: Cell<bool>,
    rendered: Cell<bool>,
    last_frame: Cell<i64>,
    started: Cell<i64>,
    notes: RefCell<Vec<String>>,
    /// When the camera last sent video (boot-clock seconds).
    last_data: Cell<i64>,
    /// Freezes while data kept coming (a stuck decoder): after two, sound goes off for this screen.
    stalls: Cell<u32>,
    audio_forced_off: Cell<bool>,
    sound_note_dismissed: Cell<bool>,
    /// Snapshot refresh while there's no video.
    snap_timer: RefCell<Option<glib::SourceId>>,
    on_state: RefCell<Vec<std::rc::Rc<dyn Fn(bool)>>>,
    /// A stop waiting a moment after the view left the screen: moving it (fullscreen, landscape)
    /// maps it again straight away, and the connection carries on.
    pending_stop: RefCell<Option<glib::SourceId>>,
}

#[derive(Clone)]
pub struct Live(Rc<Inner>);

fn now() -> i64 {
    glib::monotonic_time() / 1_000_000
}

impl Live {
    /// The live view of `camera` playing `stream` (a go2rtc stream name).
    pub fn new(camera: &str, stream: &str, muted: bool, show_notes: bool) -> Live {
        init();
        let root = gtk::Overlay::new();
        root.add_css_class("video-box");
        let video = img::picture(false);
        root.set_child(Some(&video));
        let snap = img::picture(false);
        root.add_overlay(&snap);
        let note = util::vbox(2);
        note.add_css_class("video-note");
        note.set_halign(gtk::Align::Start);
        note.set_valign(gtk::Align::End);
        note.set_margin_start(8);
        note.set_margin_bottom(8);
        // Clear of the camera page's sound and fullscreen buttons in the other corner.
        note.set_margin_end(104);
        note.set_visible(false);
        root.add_overlay(&note);
        let live = Live(Rc::new(Inner {
            camera: camera.to_string(),
            stream: RefCell::new(stream.to_string()),
            muted: Cell::new(muted),
            audio: Cell::new(!muted),
            show_notes,
            root,
            video,
            snap,
            note,
            pipeline: RefCell::new(None),
            bus_watch: RefCell::new(None),
            feed: RefCell::new(None),
            epoch: Cell::new(0),
            running: Cell::new(false),
            snapshots: Cell::new(false),
            rendered: Cell::new(false),
            last_frame: Cell::new(0),
            started: Cell::new(0),
            notes: RefCell::new(vec![]),
            last_data: Cell::new(0),
            stalls: Cell::new(0),
            audio_forced_off: Cell::new(false),
            sound_note_dismissed: Cell::new(false),
            snap_timer: RefCell::new(None),
            on_state: RefCell::new(vec![]),
            pending_stop: RefCell::new(None),
        }));
        // Tap the note to try video again (or to put the "sound off" note away).
        let w = Rc::downgrade(&live.0);
        util::clickable(&live.0.note, move || {
            if let Some(i) = w.upgrade() {
                if i.snapshots.get() {
                    Live(i).retry();
                } else {
                    i.sound_note_dismissed.set(true);
                    Live(i).redraw_note();
                }
            }
        });
        // Streams only while shown: leaving the screen (or locking) drops the connection, and coming
        // back starts a fresh one at the live edge.
        let w = Rc::downgrade(&live.0);
        live.0.root.connect_map(move |_| {
            if let Some(i) = w.upgrade() {
                if let Some(id) = { let v = i.pending_stop.borrow_mut().take(); v } {
                    id.remove();
                }
                Live(i).start();
            }
        });
        let w = Rc::downgrade(&live.0);
        live.0.root.connect_unmap(move |_| {
            if let Some(i) = w.upgrade() {
                // Locked: stops at once, nothing of the cameras keeps streaming.
                if crate::ui::lock::is_locked() {
                    Live(i).stop();
                    return;
                }
                let w2 = Rc::downgrade(&i);
                let id = glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                    if let Some(i) = w2.upgrade() {
                        i.pending_stop.replace(None);
                        if !i.root.is_mapped() {
                            Live(i).stop();
                        }
                    }
                });
                if let Some(old) = i.pending_stop.replace(Some(id)) {
                    old.remove();
                }
            }
        });
        // Another app on top, or the screen off: the page stays mapped, and nobody sees the stream.
        let (w, w2) = (Rc::downgrade(&live.0), Rc::downgrade(&live.0));
        crate::ui::covered::watch(
            &live.0.root,
            move || {
                if let Some(i) = w.upgrade() {
                    Live(i).stop();
                }
            },
            move || {
                if let Some(i) = w2.upgrade() {
                    Live(i).start();
                }
            },
        );
        live
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.0.root
    }

    pub fn set_stream(&self, stream: &str) {
        if *self.0.stream.borrow() == stream {
            return;
        }
        self.0.stream.replace(stream.to_string());
        self.0.notes.borrow_mut().clear();
        self.0.snapshots.set(false);
        if self.0.running.get() {
            self.restart();
        }
    }

    pub fn set_muted(&self, muted: bool) {
        self.0.muted.set(muted);
        if let Some(p) = self.0.pipeline.borrow().as_ref() {
            p.set_muted(muted);
        }
        self.redraw_note();
        // Unmuting a stream that started without sound: a live stream can't go back to pick the sound
        // up, so a fresh connection with sound starts at the live edge (unless sound was turned off
        // because the video kept freezing with it).
        if !muted && !self.0.audio.get() && !self.0.audio_forced_off.get() {
            self.0.audio.set(true);
            if self.0.running.get() && !self.0.snapshots.get() {
                self.restart();
            }
        }
    }

    pub fn retry(&self) {
        self.0.notes.borrow_mut().clear();
        self.0.snapshots.set(false);
        self.restart();
    }

    fn restart(&self) {
        self.stop();
        self.start();
    }

    fn show_snap(&self, on: bool) {
        self.0.snap.set_visible(on);
        if on {
            if self.0.snap_timer.borrow().is_none() {
                let path = frigate::latest_jpg(&self.0.camera, 720);
                let pic = self.0.snap.clone();
                // A first picture straight away, then twice a second.
                img::refreshing(&pic, path.clone(), 0, None);
                let w = Rc::downgrade(&self.0);
                let id = glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
                    let Some(i) = w.upgrade() else { return glib::ControlFlow::Break };
                    if i.root.is_mapped() && !crate::ui::lock::is_locked() {
                        img::refreshing(&i.snap, path.clone(), 0, None);
                    }
                    glib::ControlFlow::Continue
                });
                self.0.snap_timer.replace(Some(id));
            }
        } else if let Some(id) = { let v = self.0.snap_timer.borrow_mut().take(); v } {
            id.remove();
        }
    }

    fn redraw_note(&self) {
        while let Some(c) = self.0.note.first_child() {
            self.0.note.remove(&c);
        }
        let sound_note = !self.0.snapshots.get() && self.0.audio_forced_off.get() && !self.0.muted.get() && !self.0.sound_note_dismissed.get() && self.0.show_notes;
        if sound_note {
            self.0.note.set_visible(true);
            self.0.note.append(&util::label(t("Sound off: video kept freezing with sound on this phone"), &["video-note-title"]));
            return;
        }
        let show = self.0.snapshots.get() && self.0.show_notes;
        self.0.note.set_visible(show);
        if show {
            self.0.note.append(&util::label(t("Snapshot mode · tap to retry video"), &["video-note-title"]));
            for n in self.0.notes.borrow().iter() {
                let l = util::label(n, &["video-note-text"]);
                l.set_lines(2);
                l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                l.set_max_width_chars(42);
                self.0.note.append(&l);
            }
        }
    }

    fn to_snapshots(&self, why: Option<String>) {
        if let Some(w) = why {
            self.0.notes.borrow_mut().push(w);
        }
        self.stop();
        self.0.running.set(true);
        self.0.snapshots.set(true);
        self.show_snap(true);
        self.redraw_note();
        let held = self.0.on_state.borrow().clone();
        for f in held.iter() {
            f(false);
        }
    }

    pub fn stop(&self) {
        self.0.epoch.set(self.0.epoch.get() + 1);
        self.0.running.set(false);
        self.0.feed.replace(None);
        self.0.bus_watch.replace(None);
        self.0.pipeline.take();
        self.show_snap(false);
    }

    pub fn start(&self) {
        if self.0.running.get() || !self.0.root.is_mapped() {
            return;
        }
        self.0.running.set(true);
        if self.0.snapshots.get() {
            self.show_snap(true);
            self.redraw_note();
            return;
        }
        let epoch = self.0.epoch.get() + 1;
        self.0.epoch.set(epoch);
        self.0.rendered.set(false);
        self.0.started.set(now());
        self.0.last_frame.set(0);
        self.show_snap(true);
        self.redraw_note();
        let Ok(playbin) = gst::ElementFactory::make("playbin").build() else {
            self.to_snapshots(Some(f("{a0}: {a1}", &[("a0", &t("Video") as &dyn std::fmt::Display), ("a1", &"playbin" as &dyn std::fmt::Display)])));
            return;
        };
        let w = Rc::downgrade(&self.0);
        let Some(sink) = paintable_sink(&self.0.video, move || {
            if let Some(i) = w.upgrade() {
                if i.epoch.get() == epoch {
                    i.last_frame.set(now());
                    if !i.rendered.get() {
                        i.rendered.set(true);
                        let l = Live(i.clone());
                        l.show_snap(false);
                        let held = i.on_state.borrow().clone();
                        for f in held.iter() {
                            f(true);
                        }
                    }
                }
            }
        }) else {
            self.to_snapshots(Some(f("{a0}: {a1}", &[("a0", &t("Video") as &dyn std::fmt::Display), ("a1", &"gtk4paintablesink" as &dyn std::fmt::Display)])));
            return;
        };
        playbin.set_property("video-sink", &sink);
        playbin.set_property("uri", "appsrc://");
        let audio = self.0.audio.get();
        playbin.set_property_from_str("flags", &flags(audio).to_string());
        playbin.set_property("mute", self.0.muted.get());
        let src: Arc<Mutex<Option<gst_app::AppSrc>>> = Arc::new(Mutex::new(None));
        let s2 = src.clone();
        playbin.connect("source-setup", false, move |v| {
            if let Some(el) = v.get(1).and_then(|x| x.get::<gst::Element>().ok()) {
                if let Ok(a) = el.downcast::<gst_app::AppSrc>() {
                    a.set_property("is-live", false);
                    a.set_stream_type(gst_app::AppStreamType::Stream);
                    a.set_format(gst::Format::Bytes);
                    a.set_max_bytes(MAX_QUEUED * 2);
                    a.set_property("block", false);
                    *s2.lock().unwrap() = Some(a);
                }
            }
            None
        });
        // Errors from the player.
        let bus = playbin.bus().expect("bus");
        let w = Rc::downgrade(&self.0);
        let watch = bus
            .add_watch_local(move |_, msg| {
                let Some(i) = w.upgrade() else { return glib::ControlFlow::Break };
                if i.epoch.get() != epoch {
                    return glib::ControlFlow::Break;
                }
                match msg.view() {
                    gst::MessageView::Error(e) => {
                        let l = Live(i.clone());
                        if i.rendered.get() {
                            // Was working and dropped: reconnect the same way.
                            l.restart();
                        } else {
                            l.to_snapshots(Some(f("{a0}: {a1}", &[("a0", &t("Video") as &dyn std::fmt::Display), ("a1", &e.error().to_string() as &dyn std::fmt::Display)])));
                        }
                    }
                    gst::MessageView::Eos(_) => {
                        let l = Live(i.clone());
                        if i.rendered.get() { l.restart() } else { l.to_snapshots(None) }
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .ok();
        self.0.bus_watch.replace(watch);
        if let Some(hand) = Hand::new(&playbin) {
            hand.set_state(gst::State::Playing);
            self.0.pipeline.replace(Some(hand));
        }
        // The camera's bytes, from the websocket into appsrc (on Tokio).
        let stream = self.0.stream.borrow().clone();
        let w = Rc::downgrade(&self.0);
        let guard = rt::forward(
            move || {
                let (tx, rx) = async_channel::unbounded::<Ev>();
                rt::rt().spawn(async move {
                    let r = feed(&stream, src, &tx).await;
                    let _ = tx.send(Ev::Fail(r.err().map(|e| describe(&e)).unwrap_or_else(|| t("the live stream was closed by the server").to_string()))).await;
                });
                rx
            },
            move |ev| {
                let Some(i) = w.upgrade() else { return };
                if i.epoch.get() != epoch {
                    return;
                }
                if let Ev::Data = ev {
                    i.last_data.set(now());
                }
                if let Ev::Fail(why) = ev {
                    let l = Live(i.clone());
                    if i.rendered.get() {
                        l.restart();
                    } else {
                        l.to_snapshots(Some(f("{a0}: {a1}", &[("a0", &t("Video") as &dyn std::fmt::Display), ("a1", &why as &dyn std::fmt::Display)])));
                    }
                }
            },
        );
        self.0.feed.replace(Some(guard));
        // No picture after a while: snapshots. A picture that stops moving: reconnect.
        let w = Rc::downgrade(&self.0);
        glib::timeout_add_seconds_local(1, move || {
            let Some(i) = w.upgrade() else { return glib::ControlFlow::Break };
            if i.epoch.get() != epoch || !i.running.get() {
                return glib::ControlFlow::Break;
            }
            let n = now();
            let l = Live(i.clone());
            if !i.rendered.get() {
                if n - i.started.get() >= NO_FRAMES_S {
                    l.to_snapshots(Some(t("Video: no frames received").to_string()));
                    return glib::ControlFlow::Break;
                }
            } else if n - i.last_frame.get() >= FRAME_STALL_S {
                // Only a freeze while video kept arriving (a stuck decoder, not the network) counts
                // towards turning the sound off.
                if n - i.last_data.get() < 3 {
                    i.stalls.set(i.stalls.get() + 1);
                }
                if i.stalls.get() >= 2 && i.audio.get() && !i.muted.get() && !i.audio_forced_off.get() {
                    i.audio_forced_off.set(true);
                    i.audio.set(false);
                }
                l.restart();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}

fn describe(e: &anyhow::Error) -> String {
    if let Some(w) = e.downcast_ref::<ws::WsError>() {
        return match w.code {
            401 | 403 => f("login rejected (HTTP {a0})", &[("a0", &w.code as &dyn std::fmt::Display)]),
            404 => t("stream not found (HTTP 404) — check the go2rtc stream name").into(),
            c => f("HTTP {a0}", &[("a0", &c as &dyn std::fmt::Display)]),
        };
    }
    crate::plain::cause(&format!("{e:#}"))
}

async fn feed(stream: &str, src: Arc<Mutex<Option<gst_app::AppSrc>>>, tx: &async_channel::Sender<Ev>) -> anyhow::Result<()> {
    let (mut r, mut w) = ws::connect(&format!("/live/mse/api/ws?src={}", enc(stream))).await?;
    w.text(&serde_json::json!({"type": "mse", "value": CODECS}).to_string()).await?;
    let mut early: Vec<Vec<u8>> = vec![];
    loop {
        let msg = tokio::select! {
            m = tokio::time::timeout(std::time::Duration::from_secs(15), r.next()) => m,
            c = w.wait_ctl() => {
                if let Some((op, p)) = c { w.send_ctl(op, &p).await?; }
                continue;
            }
        };
        let msg = match msg {
            Err(_) => anyhow::bail!(t("no data from the live stream")),
            Ok(m) => m?,
        };
        let Some(msg) = msg else { return Ok(()) };
        match msg {
            ws::Msg::Text(text) => {
                let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                if v.get("type").and_then(|x| x.as_str()) == Some("error") {
                    anyhow::bail!("go2rtc: {}", v.get("value").and_then(|x| x.as_str()).unwrap_or(""));
                }
            }
            ws::Msg::Binary(b) => {
                let a = src.lock().unwrap().clone();
                match a {
                    None => early.push(b),
                    Some(a) => {
                        for e in early.drain(..) {
                            let _ = a.push_buffer(gst::Buffer::from_mut_slice(e));
                        }
                        // The player stopped reading (stalled decoder, or far behind): don't pile up
                        // video in memory; drop the connection so it reconnects at the live edge.
                        if a.current_level_bytes() > MAX_QUEUED {
                            anyhow::bail!(t("the live stream fell behind"));
                        }
                        if a.push_buffer(gst::Buffer::from_mut_slice(b)).is_err() {
                            return Ok(());
                        }
                        let _ = tx.try_send(Ev::Data);
                    }
                }
            }
        }
    }
}
