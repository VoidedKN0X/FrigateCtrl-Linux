// SPDX-License-Identifier: GPL-3.0-only
//! A GStreamer player for recordings (Frigate's HLS VOD), exports and preview clips: playbin reading
//! through the local proxy (so the login and pinned certificate apply), drawn by gtk4paintablesink.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gst::prelude::*;
use gtk::glib;

use super::hand::Hand;

#[derive(Default)]
struct Callbacks {
    eos: Option<std::rc::Rc<dyn Fn()>>,
    error: Option<std::rc::Rc<dyn Fn(String)>>,
    loading: Option<std::rc::Rc<dyn Fn(bool)>>,
    playing: Option<std::rc::Rc<dyn Fn(bool)>>,
    frame: Option<std::rc::Rc<dyn Fn()>>,
}

struct Inner {
    playbin: gst::Element,
    /// What playbin is told goes through this: a sound service that hangs may not hold the window.
    hand: Hand,
    _watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    cb: RefCell<Callbacks>,
    /// A seek waiting for the pipeline to be ready (ms), and whether to play afterwards.
    pending: Cell<Option<(i64, bool, bool)>>,
    rate: Cell<f64>,
    want_play: Cell<bool>,
    loaded: Cell<bool>,
}

#[derive(Clone)]
pub struct Player(Rc<Inner>);

impl Player {
    pub fn new(pic: &gtk::Picture, with_audio: bool) -> Option<Player> {
        crate::media::live::init();
        let playbin = gst::ElementFactory::make("playbin").build().ok()?;
        // Recordings play with their sound. The live view mutes the app's stream ("Start without
        // sound"), and the phone's sound server remembers that per app: without this, recordings
        // stayed silent after a muted live view.
        playbin.set_property("mute", false);
        let weak: Rc<RefCell<Option<std::rc::Weak<Inner>>>> = Rc::new(RefCell::new(None));
        let w2 = weak.clone();
        let sink = crate::media::live::paintable_sink(pic, move || {
            let i = w2.borrow().as_ref().and_then(|w| w.upgrade());
            if let Some(i) = i {
                if let Some(f) = { let c = i.cb.borrow().frame.clone(); c } {
                    f();
                }
            }
        })?;
        playbin.set_property("video-sink", &sink);
        // Every source: a recording comes in pieces, each fetched by one of its own.
        playbin.downcast_ref::<gst::Bin>()?.connect_deep_element_added(|_, _, el| crate::direct::source(el));
        let flags = 0x1 | if with_audio { 0x2 } else { 0 } | 0x10 | 0x200 | 0x400;
        playbin.set_property_from_str("flags", &flags.to_string());
        let p = Player(Rc::new(Inner { hand: Hand::new(&playbin)?, playbin: playbin.clone(), _watch: RefCell::new(None), cb: RefCell::new(Callbacks::default()), pending: Cell::new(None), rate: Cell::new(1.0), want_play: Cell::new(false), loaded: Cell::new(false) }));
        weak.replace(Some(Rc::downgrade(&p.0)));
        let bus = playbin.bus()?;
        let w = Rc::downgrade(&p.0);
        let watch = bus
            .add_watch_local(move |_, msg| {
                let Some(i) = w.upgrade() else { return glib::ControlFlow::Break };
                let me = Player(i.clone());
                // About what was open before.
                if i.hand.between() && !matches!(msg.view(), gst::MessageView::StateChanged(_)) {
                    return glib::ControlFlow::Continue;
                }
                match msg.view() {
                    gst::MessageView::Eos(_) => {
                        if let Some(f) = { let c = i.cb.borrow().eos.clone(); c } {
                            f();
                        }
                    }
                    gst::MessageView::Error(e) => {
                        if let Some(f) = { let c = i.cb.borrow().loading.clone(); c } {
                            f(false);
                        }
                        if let Some(f) = { let c = i.cb.borrow().error.clone(); c } {
                            f(e.error().to_string());
                        }
                    }
                    gst::MessageView::AsyncDone(_) => {
                        if let Some((ms, play, accurate)) = i.pending.take() {
                            me.do_seek(ms, accurate);
                            i.want_play.set(play);
                            i.hand.set_state(if play { gst::State::Playing } else { gst::State::Paused });
                        } else if let Some(f) = { let c = i.cb.borrow().loading.clone(); c } {
                            f(false);
                        }
                    }
                    gst::MessageView::Buffering(b) => {
                        if let Some(f) = { let c = i.cb.borrow().loading.clone(); c } {
                            f(b.percent() < 100);
                        }
                    }
                    gst::MessageView::StateChanged(s) if s.src().map(|x| x == &i.playbin).unwrap_or(false) => {
                        if let Some(f) = { let c = i.cb.borrow().playing.clone(); c } {
                            f(s.current() == gst::State::Playing);
                        }
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .ok();
        p.0._watch.replace(watch);
        Some(p)
    }

    pub fn on_eos(&self, f: impl Fn() + 'static) {
        self.0.cb.borrow_mut().eos = Some(std::rc::Rc::new(f));
    }
    pub fn on_error(&self, f: impl Fn(String) + 'static) {
        self.0.cb.borrow_mut().error = Some(std::rc::Rc::new(f));
    }
    pub fn on_loading(&self, f: impl Fn(bool) + 'static) {
        self.0.cb.borrow_mut().loading = Some(std::rc::Rc::new(f));
    }
    pub fn on_playing(&self, f: impl Fn(bool) + 'static) {
        self.0.cb.borrow_mut().playing = Some(std::rc::Rc::new(f));
    }

    /// Opens `uri` and seeks to `start_ms` once it's ready.
    pub fn load(&self, uri: &str, start_ms: i64, play: bool) {
        self.0.loaded.set(true);
        self.0.pending.set(Some((start_ms, play, true)));
        if let Some(f) = { let c = self.0.cb.borrow().loading.clone(); c } {
            f(true);
        }
        self.0.hand.load(uri.to_string(), gst::State::Paused);
    }

    fn do_seek(&self, ms: i64, accurate: bool) {
        let how = if accurate { gst::SeekFlags::ACCURATE } else { gst::SeekFlags::KEY_UNIT | gst::SeekFlags::SNAP_NEAREST };
        self.0.hand.seek_with(ms, self.0.rate.get(), how);
    }

    /// Seeks within what's loaded (`accurate` false: the nearest key frame, for scrubbing).
    pub fn seek(&self, ms: i64, accurate: bool) {
        if self.0.pending.get().is_some() {
            let (_, play, _) = self.0.pending.get().unwrap();
            self.0.pending.set(Some((ms, play, accurate)));
            return;
        }
        self.do_seek(ms, accurate);
    }

    pub fn position_ms(&self) -> Option<i64> {
        if !self.0.loaded.get() || self.0.pending.get().is_some() {
            return None;
        }
        // (Not guessed on between two answers: the speed isn't always 1.)
        self.0.hand.place.position(false)
    }

    pub fn duration_ms(&self) -> Option<i64> {
        self.0.hand.place.duration()
    }

    pub fn play(&self) {
        self.0.want_play.set(true);
        if let Some((ms, _, a)) = self.0.pending.get() {
            self.0.pending.set(Some((ms, true, a)));
            return;
        }
        self.0.hand.set_state(gst::State::Playing);
    }

    pub fn pause(&self) {
        self.0.want_play.set(false);
        if let Some((ms, _, a)) = self.0.pending.get() {
            self.0.pending.set(Some((ms, false, a)));
            return;
        }
        // (Stopped: "paused" would open the recording again, after the page was left.)
        if self.0.loaded.get() {
            self.0.hand.set_state(gst::State::Paused);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.0.want_play.get()
    }

    pub fn toggle(&self) {
        if self.is_playing() { self.pause() } else { self.play() }
    }

    /// Playback speed (0.5×–16×), applied with a seek to where it is now.
    pub fn set_rate(&self, rate: f64) {
        self.0.rate.set(rate);
        // (With the time since that was last heard: else it would jump back a little.)
        if let Some(pos) = self.position_ms().and(self.0.hand.place.position(self.is_playing())) {
            self.do_seek(pos, false);
        }
    }
}

impl Player {
    /// Lets go of the stream and the decoders (the screen was left for good).
    pub fn stop(&self) {
        self.0.pending.set(None);
        self.0.loaded.set(false);
        self.0.want_play.set(false);
        self.0.hand.set_state(gst::State::Null);
    }
}
