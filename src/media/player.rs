// SPDX-License-Identifier: GPL-3.0-only
//! A GStreamer player for recordings (Frigate's HLS VOD), exports and preview clips: playbin reading
//! through the local proxy (so the login and pinned certificate apply), drawn by gtk4paintablesink.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gst::prelude::*;
use gtk::glib;
use gtk::prelude::*;

use super::hand::Hand;
use super::hwseek;
use super::still::Still;

#[derive(Default)]
struct Callbacks {
    eos: Option<std::rc::Rc<dyn Fn()>>,
    error: Option<std::rc::Rc<dyn Fn(Option<String>)>>,
    loading: Option<std::rc::Rc<dyn Fn(bool)>>,
    playing: Option<std::rc::Rc<dyn Fn(bool)>>,
    frame: Option<std::rc::Rc<dyn Fn()>>,
}

/// For how long playbin may be at one thing; then the film hangs (the phone's video decoder can, at a jump).
const HANGS_MS: i64 = 10_000;

/// Playbin, and what belongs to it.
struct Film {
    playbin: gst::Element,
    /// What playbin is told goes through this: a sound service that hangs may not hold the window.
    hand: Hand,
    still: Still,
    /// Opened without the phone's video decoder.
    software: bool,
    _watch: gst::bus::BusWatchGuard,
}

struct Inner {
    /// (None only while another one is made.)
    film: RefCell<Option<Rc<Film>>>,
    pic: glib::WeakRef<gtk::Picture>,
    with_audio: bool,
    /// What is open, and where it was last (ms).
    uri: RefCell<String>,
    at: Cell<i64>,
    /// It was told that this one hangs.
    hangs: Cell<bool>,
    cb: RefCell<Callbacks>,
    /// A seek waiting for the pipeline to be ready (ms), and whether to play afterwards.
    pending: Cell<Option<(i64, bool, bool)>>,
    rate: Cell<f64>,
    want_play: Cell<bool>,
    loaded: Cell<bool>,
}

/// Test builds only (FRIGATECTRL_TEST_FILM=hang or error): the first film goes wrong as the phone's video decoder can.
#[cfg(feature = "testhooks")]
fn goes_wrong(hand: &Hand) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let how = std::env::var("FRIGATECTRL_TEST_FILM").unwrap_or_default();
    if how.is_empty() {
        return;
    }
    ONCE.call_once(|| {
        hand.run(move |pb| match (how.as_str(), pb.bus()) {
            ("hang", _) => std::thread::sleep(std::time::Duration::from_secs(90)),
            (_, Some(bus)) => drop(bus.post(gst::message::Error::builder(gst::CoreError::Failed, "Resource busy").src(pb).build())),
            _ => {}
        });
    });
}

/// Whether something lies ready for the phone's video decoder and no picture comes out. (A recording comes from the server:
/// while that is slow nothing lies there, and then a picture may take as long as it takes.)
fn decoder_is_full(playbin: &gst::Element) -> bool {
    // (With the picture there, it may be the sound that is waited for.)
    let sink = playbin.property::<Option<gst::Element>>("video-sink");
    if !sink.is_some_and(|s| matches!(s.state(gst::ClockTime::ZERO).0, Ok(gst::StateChangeSuccess::Async))) {
        return false;
    }
    let Some(bin) = playbin.downcast_ref::<gst::Bin>() else { return false };
    let decoder = bin.iterate_recurse().into_iter().filter_map(Result::ok).find(|e| {
        e.factory().is_some_and(|f| f.name().starts_with("v4l2") && f.has_type(gst::ElementFactoryType::DECODER))
    });
    decoder.is_some_and(|d| lies_before(&d).is_some_and(|n| n > 0))
}

/// How many pieces lie in the queue before `el`.
fn lies_before(el: &gst::Element) -> Option<u32> {
    let mut pad = el.static_pad("sink")?;
    // (Between them only what cuts the film into pictures.)
    for _ in 0..8 {
        pad = pad.peer()?;
        // The edge of a bin: what is behind it.
        while let Some(ghost) = pad.downcast_ref::<gst::GhostPad>() {
            pad = ghost.target()?;
        }
        let el = pad.parent_element()?;
        if el.factory().is_some_and(|f| f.name() == "multiqueue") {
            return pad.has_property("current-level-buffers").then(|| pad.property::<u32>("current-level-buffers"));
        }
        pad = el.static_pad("sink")?;
    }
    None
}

#[derive(Clone)]
pub struct Player(Rc<Inner>);

impl Player {
    pub fn new(pic: &gtk::Picture, with_audio: bool) -> Option<Player> {
        crate::media::live::init();
        let p = Player(Rc::new(Inner {
            film: RefCell::new(None),
            pic: pic.downgrade(),
            with_audio,
            uri: RefCell::default(),
            at: Cell::new(0),
            hangs: Cell::new(false),
            cb: RefCell::new(Callbacks::default()),
            pending: Cell::new(None),
            rate: Cell::new(1.0),
            want_play: Cell::new(false),
            loaded: Cell::new(false),
        }));
        let film = p.film(pic, false)?;
        p.0.film.replace(Some(Rc::new(film)));
        let w = Rc::downgrade(&p.0);
        glib::timeout_add_seconds_local(1, move || {
            let Some(i) = w.upgrade() else { return glib::ControlFlow::Break };
            Player(i).look();
            glib::ControlFlow::Continue
        });
        Some(p)
    }

    /// A playbin for `pic`; `software`: without the phone's video decoder.
    fn film(&self, pic: &gtk::Picture, software: bool) -> Option<Film> {
        let playbin = gst::ElementFactory::make("playbin").build().ok()?;
        hwseek::watch(&playbin, software);
        // Recordings play with their sound. The live view mutes the app's stream ("Start without
        // sound"), and the phone's sound server remembers that per app: without this, recordings
        // stayed silent after a muted live view.
        playbin.set_property("mute", false);
        let w = Rc::downgrade(&self.0);
        let sink = crate::media::live::paintable_sink(pic, move || {
            if let Some(i) = w.upgrade() {
                if let Some(f) = { let c = i.cb.borrow().frame.clone(); c } {
                    f();
                }
            }
        })?;
        playbin.set_property("video-sink", &sink);
        // Every source: a recording comes in pieces, each fetched by one of its own.
        playbin.downcast_ref::<gst::Bin>()?.connect_deep_element_added(|_, _, el| crate::direct::source(el));
        let flags = 0x1 | if self.0.with_audio { 0x2 } else { 0 } | 0x10 | 0x200 | 0x400;
        playbin.set_property_from_str("flags", &flags.to_string());
        let hand = Hand::new(&playbin)?;
        let w = Rc::downgrade(&self.0);
        let pb = playbin.downgrade();
        let watch = playbin
            .bus()?
            .add_watch_local(move |_, msg| {
                let Some(i) = w.upgrade() else { return glib::ControlFlow::Break };
                let me = Player(i.clone());
                let film = me.now();
                let Some(film) = film.filter(|f| pb.upgrade().as_ref() == Some(&f.playbin)) else { return glib::ControlFlow::Continue };
                // About what was open before.
                if film.hand.between() && !matches!(msg.view(), gst::MessageView::StateChanged(_)) {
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
                            f(Some(e.error().to_string()));
                        }
                    }
                    gst::MessageView::AsyncDone(_) => {
                        if let Some((ms, play, accurate)) = i.pending.take() {
                            me.do_seek(ms, accurate);
                            i.want_play.set(play);
                            film.hand.set_state(if play { gst::State::Playing } else { gst::State::Paused });
                        } else if let Some(f) = { let c = i.cb.borrow().loading.clone(); c } {
                            f(false);
                        }
                    }
                    gst::MessageView::Buffering(b) => {
                        if let Some(f) = { let c = i.cb.borrow().loading.clone(); c } {
                            f(b.percent() < 100);
                        }
                    }
                    gst::MessageView::StateChanged(s) if s.src().map(|x| x == &film.playbin).unwrap_or(false) => {
                        if let Some(f) = { let c = i.cb.borrow().playing.clone(); c } {
                            f(s.current() == gst::State::Playing);
                        }
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .ok()?;
        Some(Film { playbin, hand, still: Still::default(), software, _watch: watch })
    }

    fn now(&self) -> Option<Rc<Film>> {
        self.0.film.borrow().clone()
    }

    fn hand(&self, f: impl FnOnce(&Hand)) {
        if let Some(film) = self.now() {
            f(&film.hand);
        }
    }

    /// Where it is, for opening it again; and whether it hangs.
    fn look(&self) {
        if !self.0.loaded.get() {
            return;
        }
        if self.0.hangs.get() {
            return;
        }
        if let Some(ms) = self.position_ms() {
            self.0.at.set(ms);
            #[cfg(feature = "testhooks")]
            if ms > 3000 {
                self.hand(goes_wrong);
            }
        }
        let Some(film) = self.now() else { return };
        let never = self.never(&film);
        if let Some(to) = never {
            self.0.at.set(to);
        }
        if never.is_some() || film.hand.stuck_ms() > HANGS_MS {
            self.0.hangs.set(true);
            if let Some(f) = { let c = self.0.cb.borrow().loading.clone(); c } {
                f(false);
            }
            if let Some(f) = { let c = self.0.cb.borrow().error.clone(); c } {
                f(None);
            }
        }
    }

    /// The phone's video decoder was sent somewhere and no picture came from there. Where that was.
    fn never(&self, film: &Film) -> Option<i64> {
        if film.software {
            return None;
        }
        let front = self.0.pic.upgrade().is_some_and(|p| {
            p.is_mapped() && p.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_active() && !w.is_suspended())
        });
        film.still.never(&film.playbin, front && decoder_is_full(&film.playbin)).map(|ms| ms as i64)
    }

    /// Opens what is there again where it was, without the phone's video decoder. (Paused stays paused.)
    pub fn again(&self) {
        let Some(pic) = self.0.pic.upgrade() else { return };
        let (at, play) = self.0.pending.get().map_or((self.0.at.get(), self.0.want_play.get()), |(ms, play, _)| (ms, play));
        let uri = self.0.uri.borrow().clone();
        // (The one that hangs is let go of on its own thread, however long that takes.)
        let Some(film) = self.film(&pic, true) else { return };
        self.0.film.replace(Some(Rc::new(film)));
        self.load(&uri, at, play);
    }

    pub fn on_eos(&self, f: impl Fn() + 'static) {
        self.0.cb.borrow_mut().eos = Some(std::rc::Rc::new(f));
    }
    /// None: it hangs.
    pub fn on_error(&self, f: impl Fn(Option<String>) + 'static) {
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
        self.0.hangs.set(false);
        self.0.at.set(start_ms);
        self.0.uri.replace(uri.to_string());
        self.0.pending.set(Some((start_ms, play, true)));
        if let Some(f) = { let c = self.0.cb.borrow().loading.clone(); c } {
            f(true);
        }
        self.hand(|h| h.load(uri.to_string(), gst::State::Paused));
    }

    fn do_seek(&self, ms: i64, accurate: bool) {
        let how = if accurate { gst::SeekFlags::ACCURATE } else { gst::SeekFlags::KEY_UNIT | gst::SeekFlags::SNAP_NEAREST };
        self.0.at.set(ms);
        if let Some(film) = self.now() {
            film.still.jump(ms.max(0) as u64);
            film.hand.seek_with(ms, self.0.rate.get(), how);
        }
    }

    /// Where it was last seen.
    pub fn at(&self) -> i64 {
        self.0.at.get()
    }

    /// Whether it hangs; then a jump opens it again.
    pub fn hangs(&self) -> bool {
        self.0.hangs.get()
    }

    /// Seeks within what's loaded (`accurate` false: the nearest key frame, for scrubbing).
    pub fn seek(&self, ms: i64, accurate: bool) {
        if self.0.hangs.get() {
            // It takes no jump any more: opened again, there.
            self.0.at.set(ms);
            // (Still opening when it hung: again() goes where that was to begin.)
            if let Some((_, play, _)) = self.0.pending.get() {
                self.0.pending.set(Some((ms, play, accurate)));
            }
            self.again();
            return;
        }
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
        self.now()?.hand.place.position(false)
    }

    pub fn duration_ms(&self) -> Option<i64> {
        self.now()?.hand.place.duration()
    }

    pub fn play(&self) {
        self.0.want_play.set(true);
        if let Some((ms, _, a)) = self.0.pending.get() {
            self.0.pending.set(Some((ms, true, a)));
            return;
        }
        self.hand(|h| h.set_state(gst::State::Playing));
    }

    pub fn pause(&self) {
        self.0.want_play.set(false);
        if let Some((ms, _, a)) = self.0.pending.get() {
            self.0.pending.set(Some((ms, false, a)));
            return;
        }
        // (Stopped: "paused" would open the recording again, after the page was left.)
        if self.0.loaded.get() {
            self.hand(|h| h.set_state(gst::State::Paused));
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
        if self.0.hangs.get() {
            return;
        }
        // (With the time since that was last heard: else it would jump back a little.)
        if let Some(pos) = self.position_ms().and(self.now().and_then(|f| f.hand.place.position(self.is_playing()))) {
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
        self.hand(|h| h.set_state(gst::State::Null));
    }
}
