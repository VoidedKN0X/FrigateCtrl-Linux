// SPDX-License-Identifier: GPL-3.0-only
//! History (HistoryScreen.kt, Playback.kt, PreviewScrub.kt, RecordingTail.kt): Frigate's
//! recordings through its VOD HLS endpoint in one-hour windows, a precise timeline with recordings,
//! motion and alerts, scrub pictures from Frigate's preview clips that follow your finger, the events
//! list, clips to save or share, server exports, and the date picker.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::{frigate, proxy};
use crate::data::{clips, prefs, session};
use crate::i18n::{f, pf, t};
use crate::media::{player::Player, zoom::Zoom};
use crate::rt;
use crate::ui::timeline::{self, MAX_SPP, MIN_SPP, Timeline};
use crate::ui::util;
use crate::ui::window::Window;

/// After this many refreshes of only the newest part (one every 30 s), the whole chunk loads again.
const TAILS_PER_FULL_LOAD: u32 = 9;
const SPEEDS: [f64; 6] = [1.0, 2.0, 4.0, 8.0, 16.0, 0.5];

#[derive(Clone, Copy)]
struct Clip {
    start: f64,
    dur_ms: i64,
}

/// Frigate's VOD skips gaps between recordings, so time and position are mapped through the segments.
struct Window_ {
    start: i64,
    end: i64,
    clips: Vec<Clip>,
}

impl Window_ {
    fn position_at(&self, t0: f64) -> i64 {
        let mut acc = 0i64;
        for c in &self.clips {
            let end = c.start + c.dur_ms as f64 / 1000.0;
            if t0 < c.start {
                return acc;
            }
            if t0 < end {
                return acc + ((t0 - c.start) * 1000.0) as i64;
            }
            acc += c.dur_ms;
        }
        (acc - 1).max(0)
    }
    fn time_at(&self, pos: i64) -> f64 {
        let mut acc = 0i64;
        for c in &self.clips {
            if pos < acc + c.dur_ms {
                return c.start + (pos - acc) as f64 / 1000.0;
            }
            acc += c.dur_ms;
        }
        self.clips.last().map(|c| c.start + c.dur_ms as f64 / 1000.0).unwrap_or(0.0)
    }
    /// The film's length.
    fn length_ms(&self) -> i64 {
        self.clips.iter().map(|c| c.dur_ms).sum()
    }
    fn contains(&self, t0: f64) -> bool {
        !self.clips.is_empty() && t0 >= self.start as f64 && t0 < self.end as f64 - 1.0
    }
}

/// The film ended long before its end: the server no longer sent the next piece (GStreamer calls that an end too). Over a
/// long window the lengths Frigate gives for the pieces may add up to something else than the film's own time.
fn stopped_early(at_ms: i64, length_ms: i64) -> bool {
    at_ms + (length_ms / 20).max(15_000) < length_ms
}

fn build_clips(segs: &[frigate::Segment], ws: f64, we: f64) -> Vec<Clip> {
    let mut out = vec![];
    for s in segs {
        if s.end <= ws || s.start >= we {
            continue;
        }
        let mut d = if s.duration.is_finite() && s.duration > 0.0 { s.duration } else { s.end - s.start };
        if ws > s.start {
            d -= ws - s.start;
        }
        if s.end > we {
            d -= s.end - we;
        }
        let ms = (d * 1000.0) as i64;
        if ms > 0 {
            out.push(Clip { start: s.start.max(ws), dur_ms: ms });
        }
    }
    out
}

struct Hist {
    win: Window,
    camera: String,
    player: Player,
    tl: Timeline,
    window: RefCell<Option<Window_>>,
    load_gen: Cell<u64>,
    loading: Cell<bool>,
    no_recording: Cell<bool>,
    speed: Cell<f64>,
    was_playing: Cell<bool>,
    last_fast_seek: Cell<i64>,
    preroll: f64,
    segments: RefCell<Vec<frigate::Segment>>,
    reviews: RefCell<Vec<frigate::Review>>,
    seg_load: Cell<(i64, u32)>,
    bucket: Cell<i64>,
    clip_start: Cell<Option<f64>>,
    clip_busy: Cell<bool>,
    // Scrub previews.
    preview: Option<Player>,
    preview_clips: RefCell<(f64, f64, Vec<frigate::PreviewClip>)>,
    preview_loaded: RefCell<Option<String>>,
    preview_time: Cell<Option<f64>>,
    preview_gen: Cell<u64>,
    // Widgets.
    spinner: adw::Spinner,
    no_rec_chip: gtk::Box,
    error_chip: gtk::Box,
    error_label: gtk::Label,
    error_again: gtk::Button,
    speed_chip_label: gtk::Label,
    speed_button: gtk::Button,
    play_button: gtk::Button,
    preview_video: gtk::Picture,
    preview_img: gtk::Picture,
    date_label: gtk::Label,
    time_label: gtk::Label,
    tenth_label: gtk::Label,
    span_label: gtk::Label,
    clip_bar: gtk::Box,
    clip_len: gtk::Label,
    clip_range: gtk::Label,
    clip_buttons: gtk::Box,
    clip_spinner: adw::Spinner,
    events_badge: gtk::Label,
    scissors: Vec<gtk::Button>,
    watch_holder: gtk::Box,
}

impl Hist {
    fn set_loading(&self, on: bool) {
        self.loading.set(on);
        self.spinner.set_visible(on && self.preview_time.get().is_none());
    }

    fn set_no_recording(&self, on: bool) {
        self.no_recording.set(on);
        self.no_rec_chip.set_visible(on && self.preview_time.get().is_none());
    }

    fn set_error(&self, e: Option<String>) {
        self.error_chip.set_visible(e.is_some());
        if let Some(e) = e {
            self.error_label.set_text(&e);
        }
        self.error_again.set_visible(false);
    }

    /// The player's own fault: with a button that opens the recording again.
    fn player_error(&self, e: Option<String>) {
        self.set_error(Some(e.map_or(t("The video stopped.").to_string(), |e| f("Playback error: {a0}", &[("a0", &e as &dyn std::fmt::Display)]))));
        self.error_again.set_visible(true);
    }

    fn current_time(&self) -> Option<f64> {
        let w = self.window.borrow();
        let w = w.as_ref()?;
        let pos = self.player.position_ms()?;
        Some(w.time_at(pos))
    }

    fn in_window(&self, t0: f64) -> bool {
        self.window.borrow().as_ref().map(|w| w.contains(t0)).unwrap_or(false)
    }

    /// Seek to wall-clock `t0`; loads another one-hour window when it's outside this one.
    fn seek(self: &Rc<Self>, t0: f64, play: bool, fast: bool) {
        if self.in_window(t0) {
            // (The player's own message stays, with its button: a jump doesn't mend that. When it hangs, it does.)
            if !self.error_again.get_visible() || self.player.hangs() {
                self.set_error(None);
            }
            let pos = self.window.borrow().as_ref().map(|w| w.position_at(t0)).unwrap_or(0);
            self.player.seek(pos, !fast);
            if !fast {
                if play { self.player.play() } else { self.player.pause() }
            }
            self.set_no_recording(false);
            return;
        }
        if fast {
            return;
        }
        self.load_window(t0, play);
    }

    fn load_window(self: &Rc<Self>, t0: f64, play: bool) {
        let g = self.load_gen.get() + 1;
        self.load_gen.set(g);
        self.set_error(None);
        self.set_loading(true);
        self.set_no_recording(false);
        let me = self.clone();
        rt::spawn_local(async move {
            let now = util::now_f();
            let ws = t0.floor() as i64 - 600;
            let we = (ws + 3600).min(now.floor() as i64);
            let cam = me.camera.clone();
            let r = rt::run(async move { frigate::recordings(&cam, ws as f64, we as f64).await }).await;
            if me.load_gen.get() != g {
                return;
            }
            let segs = match r {
                Ok(s) => s,
                Err(e) => {
                    me.set_loading(false);
                    me.set_error(Some(util::err_text(&e)));
                    return;
                }
            };
            let clips = build_clips(&segs, ws as f64, we as f64);
            let covers = clips.last().map(|c| c.start + c.dur_ms as f64 / 1000.0 >= t0).unwrap_or(false);
            if !covers {
                me.set_loading(false);
                me.set_no_recording(true);
                me.player.pause();
                return;
            }
            let w = Window_ { start: ws, end: we, clips };
            let pos = w.position_at(t0);
            me.window.replace(Some(w));
            let uri = proxy::local_url(&frigate::vod_url(&me.camera, ws, we));
            me.player.load(&uri, pos, play);
            if me.speed.get() != 1.0 {
                me.player.set_rate(me.speed.get());
            }
        });
    }

    fn seek_to(self: &Rc<Self>, t0: f64, play: bool) {
        let target = t0.min(util::now_f() - 15.0);
        self.tl.set_center(target);
        self.update_readout();
        self.seek(target, play, false);
    }

    fn step(self: &Rc<Self>, delta: f64) {
        let base = self.current_time().unwrap_or(self.tl.center());
        let playing = self.player.is_playing();
        self.seek_to(base + delta, playing);
    }

    fn jump_event(self: &Rc<Self>, next: bool) {
        let c = self.tl.center();
        let pre = self.preroll;
        let r = {
            let reviews = self.reviews.borrow();
            if next { reviews.iter().find(|r| r.start - pre > c + 1.0).cloned() } else { reviews.iter().rev().find(|r| r.start - pre < c - 2.0).cloned() }
        };
        if let Some(r) = r {
            self.seek_to(r.start - pre, true);
        }
    }

    fn update_readout(&self) {
        let c = self.tl.center();
        self.date_label.set_text(&util::fmt_time(c, "%A %e %B").replace("  ", " ").to_uppercase());
        self.time_label.set_text(&util::fmt_time(c, "%H:%M:%S"));
        self.tenth_label.set_text(&format!(".{}", ((c * 10.0) as i64).rem_euclid(10)));
        let w = self.tl.widget().width().max(300) as f64;
        self.span_label.set_text(&timeline::zoom_label(self.tl.spp() * w));
        if let Some(a) = self.clip_start.get() {
            self.tl.set_selection(Some((a, c)));
            self.update_clip_bar();
        }
    }

    fn update_speed(&self) {
        let s = self.speed.get();
        let label = if s < 1.0 { format!("{s}×") } else { format!("{}×", s as i64) };
        self.speed_button.set_label(&label);
        self.speed_chip_label.set_text(&if s == 1.0 { t("PLAYBACK").to_string() } else { f("PLAYBACK · {a0}", &[("a0", &label as &dyn std::fmt::Display)]) });
    }

    fn update_clip_bar(&self) {
        let Some(start) = self.clip_start.get() else {
            self.clip_bar.set_visible(false);
            self.tl.set_selection(None);
            for b in &self.scissors {
                b.remove_css_class("accent-square");
            }
            return;
        };
        for b in &self.scissors {
            b.add_css_class("accent-square");
        }
        self.clip_bar.set_visible(true);
        let end = self.tl.center();
        let (a, b) = (start.min(end), start.max(end));
        let len = (b - a) as i64;
        self.clip_len.set_text(&f("Clip · {a0}:{a1}", &[("a0", &(len / 60) as &dyn std::fmt::Display), ("a1", &format!("{:02}", len % 60) as &dyn std::fmt::Display)]));
        self.clip_range.set_text(&if len < 1 { t("Scrub to where the clip should end").to_string() } else { format!("{} → {}", util::fmt_time(a, "%H:%M:%S"), util::fmt_time(b, "%H:%M:%S")) });
        self.clip_buttons.set_visible(!self.clip_busy.get());
        self.clip_spinner.set_visible(self.clip_busy.get());
    }

    fn run_clip(self: &Rc<Self>, start: f64, end: f64, share: bool) {
        if self.clip_busy.get() {
            return;
        }
        let (a, b) = (start.min(end), start.max(end));
        if b - a < 1.0 {
            util::toast(t("Move the playhead to choose where the clip ends"));
            return;
        }
        if b - a > clips::MAX_SECONDS {
            util::toast(t("Clips can be at most 1 hour"));
            return;
        }
        self.clip_busy.set(true);
        self.update_clip_bar();
        util::toast(t("Preparing clip…"));
        let me = self.clone();
        let cam = self.camera.clone();
        rt::spawn_local(async move {
            if share {
                match rt::run(clips::share_clip(cam, a, b)).await {
                    Ok(p) => {
                        util::share_file(&p);
                        me.clip_start.set(None);
                    }
                    Err(e) => util::toast(&f("Clip failed: {a0}", &[("a0", &util::err_text(&e) as &dyn std::fmt::Display)])),
                }
            } else {
                match rt::run(clips::save_clip(cam, a, b)).await {
                    Ok(name) => {
                        util::toast(&f("Saved {a0} to Videos/FrigateCtrl", &[("a0", &name as &dyn std::fmt::Display)]));
                        me.clip_start.set(None);
                    }
                    Err(e) => util::toast(&f("Clip failed: {a0}", &[("a0", &util::err_text(&e) as &dyn std::fmt::Display)])),
                }
            }
            me.clip_busy.set(false);
            me.update_clip_bar();
        });
    }

    fn ask_export(self: &Rc<Self>, start: f64, end: f64) {
        let (a, b) = (start.min(end), start.max(end));
        if b - a < 1.0 {
            util::toast(t("Move the playhead to choose where the clip ends"));
            return;
        }
        export_dialog(self, a, b);
    }

    fn mark_reviewed(self: &Rc<Self>, ids: Vec<String>, reviewed: bool, back: impl Fn() + 'static) {
        if ids.is_empty() {
            return;
        }
        let mut changed = vec![];
        for r in self.reviews.borrow_mut().iter_mut() {
            if ids.contains(&r.id) && r.reviewed != reviewed {
                r.reviewed = reviewed;
                changed.push(r.id.clone());
            }
        }
        self.redraw_data();
        let me = Rc::downgrade(self);
        rt::spawn_local(async move {
            let Err(e) = rt::run(async move { frigate::set_reviewed(ids, reviewed).await }).await else { return };
            util::toast(&util::err_text(&e));
            // As it was: Frigate didn't take it.
            let Some(me) = me.upgrade() else { return };
            for r in me.reviews.borrow_mut().iter_mut() {
                if changed.contains(&r.id) {
                    r.reviewed = !reviewed;
                }
            }
            me.redraw_data();
            back();
        });
    }

    fn redraw_data(&self) {
        self.tl.set_data(self.segments.borrow().clone(), self.reviews.borrow().clone());
        let n = self.reviews.borrow().iter().filter(|r| !r.reviewed).count();
        self.events_badge.set_visible(n > 0);
        self.events_badge.set_text(&n.min(99).to_string());
    }

    /// Recordings and review items in 24 h around the playhead (only the newest part when refreshing).
    fn load_data(self: &Rc<Self>, refresh: bool) {
        let bucket = (self.tl.center() / 21600.0).floor() as i64;
        if !refresh && bucket == self.bucket.get() {
            return;
        }
        self.bucket.set(bucket);
        let a = bucket as f64 * 21600.0 - 43200.0;
        let b = util::now_f().min(bucket as f64 * 21600.0 + 43200.0);
        let (lb, tails) = self.seg_load.get();
        let known = self.segments.borrow().clone();
        let cut = if lb == bucket && tails < TAILS_PER_FULL_LOAD { known.last().map(|l| (l.start - 120.0).floor()).filter(|c| *c > a) } else { None };
        let me = self.clone();
        let cam = self.camera.clone();
        rt::spawn_local(async move {
            let c2 = cam.clone();
            let (segs, revs) = rt::run(async move {
                let segs = frigate::recordings(&c2, cut.unwrap_or(a), b);
                let revs = frigate::reviews(&c2, a, b);
                let (s, r) = futures_util::join!(segs, revs);
                (s.ok(), r.ok())
            })
            .await;
            if let Some(s) = segs {
                match cut {
                    Some(c) => {
                        let mut merged: Vec<frigate::Segment> = known.into_iter().filter(|x| x.start < c).collect();
                        merged.extend(s.into_iter().filter(|x| x.start >= c));
                        me.segments.replace(merged);
                        me.seg_load.set((bucket, tails + 1));
                    }
                    None => {
                        me.segments.replace(s);
                        me.seg_load.set((bucket, 0));
                    }
                }
            }
            if let Some(r) = revs {
                me.reviews.replace(r);
            }
            me.redraw_data();
        });
    }

    /// The picture while scrubbing outside the loaded window: a frame of Frigate's preview clips, or
    /// one of its cached preview frames, or (slower) a frame cut from the recording.
    fn scrub_preview(self: &Rc<Self>, t0: f64) {
        self.preview_time.set(Some(t0));
        self.spinner.set_visible(false);
        self.no_rec_chip.set_visible(false);
        let g = self.preview_gen.get() + 1;
        self.preview_gen.set(g);
        let me = self.clone();
        // Positions the finger only passes through are skipped.
        glib::timeout_add_local_once(std::time::Duration::from_millis(40), move || {
            if me.preview_gen.get() != g {
                return;
            }
            let (from, to, list) = me.preview_clips.borrow().clone();
            let me2 = me.clone();
            rt::spawn_local(async move {
                let list = if t0 < from || t0 >= to {
                    let c = me2.camera.clone();
                    let l = rt::run(async move { frigate::previews(&c, t0 - 6.0 * 3600.0, t0 + 6.0 * 3600.0).await }).await;
                    me2.preview_clips.replace((t0 - 6.0 * 3600.0, t0 + 6.0 * 3600.0, l.clone()));
                    l
                } else {
                    list
                };
                if me2.preview_gen.get() != g {
                    return;
                }
                if let (Some(clip), Some(p)) = (list.iter().find(|c| t0 >= c.start && t0 < c.end), me2.preview.as_ref()) {
                    let off = ((t0 - clip.start).max(0.0) * 1000.0) as i64;
                    if me2.preview_loaded.borrow().as_deref() != Some(clip.src.as_str()) {
                        me2.preview_loaded.replace(Some(clip.src.clone()));
                        p.load(&proxy::local_url(&clip.src), off, false);
                    } else {
                        p.seek(off, true);
                    }
                    me2.preview_video.set_visible(true);
                    me2.preview_img.set_visible(false);
                    return;
                }
                // The hour still being recorded has no clip yet: Frigate's cached frames.
                let c = me2.camera.clone();
                let tex = rt::run(async move {
                    let names = frigate::preview_frames(&c, t0 - 90.0, t0 + 2.0).await;
                    match frigate::frame_for(&names, &c, t0) {
                        Some(n) => crate::api::api().bytes(&frigate::preview_frame_url(&n)).await,
                        None => None,
                    }
                })
                .await
                .and_then(|b| crate::media::webp::texture(&b));
                if me2.preview_gen.get() != g {
                    return;
                }
                let tex = match tex {
                    Some(t) => Some(t),
                    None => crate::ui::img::texture(frigate::snapshot_at(&me2.camera, t0, 480), false).await,
                };
                if me2.preview_gen.get() != g {
                    return;
                }
                if let Some(t) = tex {
                    me2.preview_img.set_paintable(Some(&t));
                    me2.preview_img.set_visible(true);
                    me2.preview_video.set_visible(false);
                }
            });
        });
    }

    fn end_preview(&self) {
        self.preview_time.set(None);
        self.preview_gen.set(self.preview_gen.get() + 1);
        self.preview_video.set_visible(false);
        self.preview_img.set_visible(false);
        self.spinner.set_visible(self.loading.get());
        self.no_rec_chip.set_visible(self.no_recording.get());
    }
}

fn step_button(label: &str, outlined: bool) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.add_css_class(if outlined { "step-outlined" } else { "step-button" });
    if let Some(l) = b.child().and_downcast::<gtk::Label>() {
        fits_the_row(&l);
    }
    b
}

/// These rows can't go on a second line: from 1.3 times on their text no longer grows with the phone's text size (the
/// page was wider than the screen then).
fn fits_the_row(l: &gtk::Label) {
    const MOST: f64 = 1.3 * 98304.0;
    let dpi = gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()) as f64;
    if dpi > MOST {
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrFloat::new_scale(MOST / dpi));
        l.set_attributes(Some(&attrs));
    }
}

pub fn page(win: &Window, camera: &str, start_at: Option<f64>) -> adw::NavigationPage {
    let p = prefs::load();
    let now = util::now_f();
    let first = start_at.map(|a| (a - p.event_preroll as f64).min(now - 15.0)).unwrap_or(now - 60.0);
    let tl = Timeline::new(first, p.timeline_minutes as f64 * 60.0 / 380.0);
    tl.set_haptics(p.timeline_haptics);
    // ---- video ----
    let pic = crate::ui::img::picture(false);
    let Some(player) = Player::new(&pic, true) else {
        return util::page(t("History"), &util::error_box("GStreamer", None)).0;
    };
    let vov = gtk::Overlay::new();
    vov.add_css_class("video-box");
    vov.set_child(Some(&pic));
    let preview_video = crate::ui::img::picture(false);
    preview_video.set_visible(false);
    let preview = Player::new(&preview_video, false);
    vov.add_overlay(&preview_video);
    let preview_img = crate::ui::img::picture(false);
    preview_img.set_visible(false);
    vov.add_overlay(&preview_img);
    let zoom = Zoom::new(&vov);
    let vframe_ov = gtk::Overlay::new();
    vframe_ov.set_child(Some(zoom.widget()));
    let spinner = adw::Spinner::new();
    spinner.set_size_request(36, 36);
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    spinner.set_visible(false);
    spinner.set_can_target(false);
    vframe_ov.add_overlay(&spinner);
    let no_rec_chip = util::overlay_chip(t("No recording at this time"), None, false);
    no_rec_chip.set_halign(gtk::Align::Center);
    no_rec_chip.set_valign(gtk::Align::Center);
    no_rec_chip.set_visible(false);
    no_rec_chip.set_can_target(false);
    vframe_ov.add_overlay(&no_rec_chip);
    let error_chip = util::overlay_chip("", Some("alert-dot"), false);
    let error_label = error_chip.last_child().and_downcast::<gtk::Label>().unwrap();
    error_label.set_wrap(true);
    error_label.set_max_width_chars(40);
    error_label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    util::sentence_chip(&error_chip);
    error_chip.set_valign(gtk::Align::End);
    error_chip.set_margin_start(8);
    error_chip.set_margin_bottom(8);
    error_chip.set_visible(false);
    let error_again = util::again_button();
    error_chip.append(&error_again);
    vframe_ov.add_overlay(&error_chip);
    let speed_chip = util::overlay_chip(t("PLAYBACK"), Some("accent-dot"), false);
    speed_chip.set_margin_start(10);
    speed_chip.set_margin_top(10);
    speed_chip.set_can_target(false);
    let speed_chip_label = speed_chip.last_child().and_downcast::<gtk::Label>().unwrap();
    vframe_ov.add_overlay(&speed_chip);
    let zoom_chip = gtk::Button::with_label("");
    zoom_chip.add_css_class("video-chip");
    zoom_chip.set_halign(gtk::Align::End);
    zoom_chip.set_valign(gtk::Align::Start);
    zoom_chip.set_margin_top(10);
    zoom_chip.set_margin_end(10);
    zoom_chip.set_visible(false);
    vframe_ov.add_overlay(&zoom_chip);
    let z2 = zoom.clone();
    zoom_chip.connect_clicked(move |_| z2.reset());
    let zc = zoom_chip.clone();
    zoom.on_change(move |z| {
        zc.set_visible(z > 1.01);
        zc.set_label(&f("{a0}× · reset", &[("a0", &util::fmt1(z as f64) as &dyn std::fmt::Display)]));
    });
    // Landscape: buttons over the video.
    let land_buttons = util::hbox(4);
    land_buttons.set_halign(gtk::Align::End);
    land_buttons.set_valign(gtk::Align::Start);
    land_buttons.set_margin_top(6);
    land_buttons.set_margin_end(6);
    land_buttons.set_visible(false);
    vframe_ov.add_overlay(&land_buttons);
    let frame = crate::ui::ratio::RatioBox::new(16.0 / 9.0, &vframe_ov);
    frame.add_css_class("video-frame");
    frame.set_margin_start(16);
    frame.set_margin_end(16);
    // ---- header ----
    let bar = util::BackBar::new(&session::pretty(camera));
    bar.subtitle(&t("History").to_uppercase());
    let header = bar.hb.clone();
    let events_btn = util::square("view-list-symbolic", t("Events"));
    let eo = gtk::Overlay::new();
    eo.set_child(Some(&events_btn));
    let events_badge = gtk::Label::new(None);
    events_badge.add_css_class("count-badge");
    events_badge.add_css_class("corner");
    events_badge.set_halign(gtk::Align::End);
    events_badge.set_valign(gtk::Align::Start);
    events_badge.set_visible(false);
    events_badge.set_can_target(false);
    eo.add_overlay(&events_badge);
    header.pack_end(&eo);
    let date_btn = util::square("x-office-calendar-symbolic", t("Pick date"));
    header.pack_end(&date_btn);
    let motion_btn = util::square("frigate-image-search-symbolic", t("Motion search"));
    motion_btn.set_visible(false);
    header.pack_end(&motion_btn);
    let cut_btn = util::square("edit-cut-symbolic", t("Make a clip"));
    header.pack_end(&cut_btn);
    let l_cut = util::video_button("edit-cut-symbolic", t("Make a clip"));
    let l_motion = util::video_button("frigate-image-search-symbolic", t("Motion search"));
    l_motion.set_visible(false);
    let l_date = util::video_button("x-office-calendar-symbolic", t("Pick date"));
    let l_events = util::video_button("view-list-symbolic", t("Events"));
    let l_back = util::video_button("go-previous-symbolic", t("Back to live"));
    for b in [&l_cut, &l_motion, &l_date, &l_events, &l_back] {
        land_buttons.append(b);
    }
    // ---- legend ----
    let legend = util::vbox(6);
    util::margins(&legend, 8, 20, 8);
    let lrow = gtk::FlowBox::new();
    lrow.set_selection_mode(gtk::SelectionMode::None);
    lrow.set_column_spacing(14);
    lrow.set_row_spacing(4);
    lrow.set_max_children_per_line(4);
    for (cls, label) in [("rec-dot", t("Recording")), ("motion-dot", t("Motion")), ("detection-dot", t("Detection")), ("alert-dot", t("Alert"))] {
        let b = util::hbox(6);
        b.append(&util::dot(cls));
        let l = util::label(&label.to_uppercase(), &["ctrl-label"]);
        l.set_wrap(false);
        b.append(&l);
        lrow.append(&b);
    }
    legend.append(&lrow);
    legend.append(&util::label(t("Drag to scrub · pinch to zoom · tap to jump · fling for long jumps"), &["caption", "dim-label"]));
    let middle = util::scroll(&legend);
    middle.set_vexpand(true);
    // ---- dock ----
    let dock = util::vbox(0);
    dock.add_css_class("dock");
    dock.set_margin_start(12);
    dock.set_margin_end(12);
    dock.set_margin_bottom(12);
    let watch_holder = util::vbox(0);
    dock.append(&watch_holder);
    let clip_bar = util::hbox(4);
    clip_bar.add_css_class("clip-bar");
    clip_bar.set_margin_start(16);
    clip_bar.set_margin_end(16);
    clip_bar.set_margin_top(8);
    clip_bar.set_visible(false);
    let cl = util::vbox(0);
    cl.set_hexpand(true);
    let clip_len = util::line("", &["heading"]);
    let clip_range = util::line("", &["mono"]);
    cl.append(&clip_len);
    cl.append(&clip_range);
    clip_bar.append(&cl);
    let clip_spinner = adw::Spinner::new();
    clip_spinner.set_visible(false);
    clip_bar.append(&clip_spinner);
    let clip_buttons = util::hbox(0);
    let c_save = util::icon_button("folder-download-symbolic", t("Save to gallery"));
    let c_share = util::icon_button("frigate-share-symbolic", t("Share"));
    let c_export = util::icon_button("frigate-cloud-upload-symbolic", t("Export on server"));
    clip_buttons.append(&c_save);
    clip_buttons.append(&c_share);
    clip_buttons.append(&c_export);
    clip_bar.append(&clip_buttons);
    let c_cancel = util::icon_button("window-close-symbolic", t("Cancel clip"));
    clip_bar.append(&c_cancel);
    dock.append(&clip_bar);
    // The time readout and timeline zoom.
    let readout = util::hbox(8);
    util::margins(&readout, 8, 0, 6);
    readout.set_margin_start(20);
    readout.set_margin_end(12);
    let rl = util::vbox(0);
    rl.set_hexpand(true);
    let date_label = util::lines("", &["ctrl-label"]);
    rl.append(&date_label);
    let tr = util::hbox(0);
    let time_label = gtk::Label::new(None);
    time_label.add_css_class("time-big");
    let tenth_label = gtk::Label::new(None);
    tenth_label.add_css_class("time-tenth");
    tenth_label.set_valign(gtk::Align::End);
    tr.append(&time_label);
    tr.append(&tenth_label);
    rl.append(&tr);
    readout.append(&rl);
    let zbox = util::hbox(0);
    zbox.add_css_class("zoom-box");
    zbox.set_valign(gtk::Align::Center);
    let zout = util::icon_button("zoom-out-symbolic", t("Zoom timeline out"));
    let span_label = util::line("", &["mono", "dim-label"]);
    fits_the_row(&span_label);
    span_label.set_ellipsize(gtk::pango::EllipsizeMode::None); // ("15 …" at 2x; the date beside it gives way)
    let zin = util::icon_button("zoom-in-symbolic", t("Zoom timeline in"));
    zbox.append(&zout);
    zbox.append(&span_label);
    zbox.append(&zin);
    readout.append(&zbox);
    dock.append(&readout);
    let tl_frame = gtk::Frame::new(None);
    tl_frame.add_css_class("timeline-frame");
    tl_frame.set_margin_start(16);
    tl_frame.set_margin_end(16);
    tl_frame.set_child(Some(tl.widget()));
    dock.append(&tl_frame);
    // Transport.
    let tr1 = gtk::CenterBox::new();
    let tr1b = util::hbox(2);
    tr1b.set_halign(gtk::Align::Center);
    let prev = util::icon_button("media-skip-backward-symbolic", t("Previous event"));
    let m10 = step_button("−10s", false);
    let m1 = step_button("−1s", false);
    let play_button = gtk::Button::from_icon_name("media-playback-start-symbolic");
    play_button.add_css_class("play-button");
    play_button.set_tooltip_text(Some(t("Play")));
    let p1 = step_button("+1s", false);
    let p10 = step_button("+10s", false);
    let next = util::icon_button("media-skip-forward-symbolic", t("Next event"));
    for b in [&prev, &m10, &m1, &play_button, &p1, &p10, &next] {
        tr1b.append(b);
    }
    tr1.set_center_widget(Some(&tr1b));
    tr1.set_margin_top(8);
    dock.append(&tr1);
    let tr2 = util::hbox(8);
    tr2.set_halign(gtk::Align::Center);
    tr2.set_margin_top(6);
    tr2.set_margin_bottom(10);
    let m30 = step_button("−30s", true);
    let m01 = step_button(&format!("−{}s", util::fmt1(0.1)), true);
    let speed_button = gtk::Button::with_label("1×");
    speed_button.add_css_class("speed-button");
    if let Some(l) = speed_button.child().and_downcast::<gtk::Label>() {
        fits_the_row(&l);
    }
    let p01 = step_button(&format!("+{}s", util::fmt1(0.1)), true);
    let p30 = step_button("+30s", true);
    for b in [&m30, &m01, &speed_button, &p01, &p30] {
        tr2.append(b);
    }
    dock.append(&tr2);
    // On a window of 360 px "+10s" and the buttons at the top were out of sight.
    let hw = header.downgrade();
    crate::ui::fit::when_sized(&dock, move |d, width| {
        if width < 380 { d.add_css_class("narrow") } else { d.remove_css_class("narrow") }
        // The camera's name had room for three letters there, and with large text on wider screens too.
        let large = gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() as f64 > 1.1 * 98304.0);
        if let Some(h) = hw.upgrade() {
            if width < if large { 430 } else { 380 } { h.add_css_class("narrow") } else { h.remove_css_class("narrow") }
        }
    });
    let content = util::vbox(0);
    // Sideways the controls stand beside the video, which was a narrow strip above them.
    let picture = util::vbox(0);
    picture.append(&frame);
    picture.append(&middle);
    content.append(&crate::ui::beside::picture_and_controls(&picture, &dock, 0, || {}));
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    let bin = adw::BreakpointBin::new();
    bin.set_size_request(360, 140);
    bin.set_child(Some(&toolbar));
    // Landscape: the video gets all the room above the controls.
    let land = adw::Breakpoint::new(adw::BreakpointCondition::new_ratio(adw::BreakpointConditionRatioType::MinAspectRatio, 4, 3));
    land.add_setter(&toolbar, "reveal-top-bars", Some(&false.to_value()));
    land.add_setter(&middle, "visible", Some(&false.to_value()));
    land.add_setter(&land_buttons, "visible", Some(&true.to_value()));
    // Weak: the breakpoint isn't a widget, so closing the screen doesn't drop these handlers (they
    // kept the video frame and everything in it).
    let f2 = frame.downgrade();
    land.connect_apply(move |_| {
        if let Some(f) = f2.upgrade() {
            f.set_fill(true);
        }
    });
    let f2 = frame.downgrade();
    land.connect_unapply(move |_| {
        if let Some(f) = f2.upgrade() {
            f.set_fill(false);
        }
    });
    bin.add_breakpoint(land);
    let page = adw::NavigationPage::builder().title(t("History")).child(&bin).build();
    win.keep_awake_while_shown(&content);
    let h = Rc::new(Hist {
        win: win.clone(),
        camera: camera.to_string(),
        player: player.clone(),
        tl: tl.clone(),
        window: RefCell::new(None),
        load_gen: Cell::new(0),
        loading: Cell::new(false),
        no_recording: Cell::new(false),
        speed: Cell::new(1.0),
        was_playing: Cell::new(false),
        last_fast_seek: Cell::new(0),
        preroll: p.event_preroll as f64,
        segments: RefCell::new(vec![]),
        reviews: RefCell::new(vec![]),
        seg_load: Cell::new((i64::MIN, 0)),
        bucket: Cell::new(i64::MIN),
        clip_start: Cell::new(None),
        clip_busy: Cell::new(false),
        preview,
        preview_clips: RefCell::new((0.0, 0.0, vec![])),
        preview_loaded: RefCell::new(None),
        preview_time: Cell::new(None),
        preview_gen: Cell::new(0),
        spinner,
        no_rec_chip,
        error_chip,
        error_label,
        error_again: error_again.clone(),
        speed_chip_label,
        speed_button: speed_button.clone(),
        play_button: play_button.clone(),
        preview_video,
        preview_img,
        date_label,
        time_label,
        tenth_label,
        span_label,
        clip_bar,
        clip_len,
        clip_range,
        clip_buttons,
        clip_spinner,
        events_badge,
        scissors: vec![cut_btn.clone(), l_cut.clone()],
        watch_holder,
    });
    h.update_speed();
    h.update_readout();
    // ---- player events ----
    let w = Rc::downgrade(&h);
    player.on_loading(move |on| {
        if let Some(h) = w.upgrade() {
            h.set_loading(on);
        }
    });
    let w = Rc::downgrade(&h);
    player.on_playing(move |on| {
        if let Some(h) = w.upgrade() {
            h.play_button.set_icon_name(if on { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
            h.play_button.set_tooltip_text(Some(if on { t("Pause") } else { t("Play") }));
            if on {
                h.set_loading(false);
                if h.error_again.get_visible() {
                    // It does play.
                    h.set_error(None);
                }
            }
        }
    });
    let w = Rc::downgrade(&h);
    player.on_error(move |e| {
        if let Some(h) = w.upgrade() {
            h.player_error(e);
        }
    });
    let w = Rc::downgrade(&h);
    error_again.connect_clicked(move |_| {
        if let Some(h) = w.upgrade() {
            h.set_error(None);
            h.player.again();
        }
    });
    // The end of a window: carry on in the next one (unless it's now).
    let w = Rc::downgrade(&h);
    player.on_eos(move || {
        if let Some(h) = w.upgrade() {
            let (end, length) = h.window.borrow().as_ref().map(|w| (w.end as f64, w.length_ms())).unwrap_or((0.0, 0));
            if stopped_early(h.player.at(), length) {
                h.set_loading(false);
                h.player_error(None);
            } else if end < util::now_f() - 30.0 {
                h.seek(end + 0.05, true, false);
            } else {
                h.player.pause();
            }
        }
    });
    // ---- the playhead follows the player ----
    let w = Rc::downgrade(&h);
    glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
        let Some(h) = w.upgrade() else { return glib::ControlFlow::Break };
        if !h.tl.interacting() && !h.loading.get() && !h.no_recording.get() && h.player.is_playing() {
            if let Some(t0) = h.current_time() {
                h.tl.set_center(t0);
                h.update_readout();
                h.load_data(false);
            }
        }
        glib::ControlFlow::Continue
    });
    // Newest recordings every 30 s while near now.
    let w = Rc::downgrade(&h);
    glib::timeout_add_seconds_local(30, move || {
        let Some(h) = w.upgrade() else { return glib::ControlFlow::Break };
        if h.tl.widget().is_mapped() && util::now_f() - h.tl.center() < 43200.0 {
            h.load_data(true);
        }
        glib::ControlFlow::Continue
    });
    // ---- the timeline ----
    let w = Rc::downgrade(&h);
    tl.on_scrub_start(move || {
        if let Some(h) = w.upgrade() {
            h.was_playing.set(h.player.is_playing());
            h.player.pause();
        }
    });
    let w = Rc::downgrade(&h);
    tl.on_scrub(move |t0| {
        let Some(h) = w.upgrade() else { return };
        h.update_readout();
        if h.in_window(t0) {
            h.end_preview();
            let ms = glib::monotonic_time() / 1000;
            if ms - h.last_fast_seek.get() > 90 {
                h.last_fast_seek.set(ms);
                h.seek(t0, false, true);
            }
        } else {
            h.scrub_preview(t0);
        }
    });
    let w = Rc::downgrade(&h);
    tl.on_scrub_end(move |t0| {
        let Some(h) = w.upgrade() else { return };
        h.end_preview();
        h.seek_to(t0, h.was_playing.get());
        h.load_data(false);
    });
    let w = Rc::downgrade(&h);
    tl.on_zoom(move || {
        if let Some(h) = w.upgrade() {
            h.update_readout();
        }
    });
    let t2 = tl.clone();
    zout.connect_clicked(move |_| t2.set_spp((t2.spp() * 2.0).clamp(MIN_SPP, MAX_SPP)));
    let t2 = tl.clone();
    zin.connect_clicked(move |_| t2.set_spp((t2.spp() / 2.0).clamp(MIN_SPP, MAX_SPP)));
    // The opening zoom follows the timeline's real width once it's known.
    let (t2, minutes, w) = (tl.clone(), p.timeline_minutes, Rc::downgrade(&h));
    // (Once: turning the phone hides and shows the page too, and the zoom you chose stays.)
    let known = Cell::new(false);
    tl.widget().connect_map(move |a| {
        if known.replace(true) {
            return;
        }
        let (t2, w) = (t2.clone(), w.clone());
        a.add_tick_callback(move |a, _| {
            if a.width() == 0 {
                return glib::ControlFlow::Continue;
            }
            t2.set_spp(minutes as f64 * 60.0 / a.width().max(300) as f64);
            if let Some(h) = w.upgrade() {
                h.update_readout();
            }
            glib::ControlFlow::Break
        });
    });
    // ---- transport ----
    let h2 = h.clone();
    play_button.connect_clicked(move |_| {
        if h2.no_recording.get() {
            return;
        }
        if h2.player.is_playing() { h2.player.pause() } else { h2.player.play() }
    });
    for (b, d) in [(&m10, -10.0), (&m1, -1.0), (&p1, 1.0), (&p10, 10.0), (&m30, -30.0), (&m01, -0.1), (&p01, 0.1), (&p30, 30.0)] {
        let h2 = h.clone();
        b.connect_clicked(move |_| h2.step(d));
    }
    let h2 = h.clone();
    prev.connect_clicked(move |_| h2.jump_event(false));
    let h2 = h.clone();
    next.connect_clicked(move |_| h2.jump_event(true));
    let h2 = h.clone();
    speed_button.connect_clicked(move |_| {
        let i = SPEEDS.iter().position(|s| *s == h2.speed.get()).unwrap_or(0);
        let s = SPEEDS[(i + 1) % SPEEDS.len()];
        h2.speed.set(s);
        h2.player.set_rate(s);
        h2.update_speed();
    });
    // ---- header buttons ----
    for b in [&cut_btn, &l_cut] {
        let h2 = h.clone();
        b.connect_clicked(move |_| {
            let c = if h2.clip_start.get().is_none() { Some(h2.tl.center()) } else { None };
            h2.clip_start.set(c);
            h2.update_clip_bar();
            h2.update_readout();
        });
    }
    let h2 = h.clone();
    c_cancel.connect_clicked(move |_| {
        h2.clip_start.set(None);
        h2.update_clip_bar();
    });
    for (b, share) in [(&c_save, false), (&c_share, true)] {
        let h2 = h.clone();
        b.connect_clicked(move |_| {
            if let Some(s) = h2.clip_start.get() {
                h2.run_clip(s, h2.tl.center(), share);
            }
        });
    }
    let h2 = h.clone();
    c_export.connect_clicked(move |_| {
        if let Some(s) = h2.clip_start.get() {
            h2.ask_export(s, h2.tl.center());
        }
    });
    for b in [&events_btn, &l_events] {
        let h2 = h.clone();
        b.connect_clicked(move |_| events_sheet(&h2));
    }
    for b in [&date_btn, &l_date] {
        let h2 = h.clone();
        b.connect_clicked(move |_| date_dialog(&h2));
    }
    let w2 = win.clone();
    l_back.connect_clicked(move |_| w2.pop());
    for b in [&motion_btn, &l_motion] {
        let h2 = h.clone();
        b.connect_clicked(move |_| {
            h2.player.pause();
            let h3 = Rc::downgrade(&h2);
            let open: Rc<dyn Fn(f64)> = Rc::new(move |t0| {
                if let Some(h) = h3.upgrade() {
                    h.win.pop();
                    h.seek_to(t0 - h.preroll, true);
                }
            });
            h2.win.push(&crate::ui::motion::page(&h2.win, &h2.camera, open));
        });
    }
    let (m1b, m2b) = (motion_btn.clone(), l_motion.clone());
    rt::spawn_local(async move {
        if rt::run(frigate::is_018()).await {
            m1b.set_visible(true);
            m2b.set_visible(true);
        }
    });
    // Leaving for good lets go of the players (and their decoders).
    // (The navigation view outlives the screen: the handler goes when the screen has.)
    let (h2, pg) = (Rc::downgrade(&h), page.downgrade());
    let id: Rc<RefCell<Option<glib::SignalHandlerId>>> = Default::default();
    let id2 = id.clone();
    let handler = win.nav().connect_popped(move |nav, popped| {
        let Some(page) = pg.upgrade() else {
            if let Some(i) = id2.take() {
                nav.disconnect(i);
            }
            return;
        };
        if &page == popped {
            if let Some(h) = h2.upgrade() {
                h.player.stop();
                if let Some(p) = &h.preview {
                    p.stop();
                }
                h.load_gen.set(h.load_gen.get() + 1);
            }
            if let Some(i) = id2.take() {
                nav.disconnect(i);
            }
        }
    });
    id.replace(Some(handler));
    // Leaving or locking pauses.
    let h2 = h.clone();
    page.connect_hidden(move |_| h2.player.pause());
    let h2 = Rc::downgrade(&h);
    crate::ui::covered::watch(
        &page,
        move || {
            if let Some(h) = h2.upgrade() {
                h.player.pause();
            }
        },
        || {},
    );
    let h2 = Rc::downgrade(&h);
    content.connect_unmap(move |c| {
        // Turning the phone hides the page for a moment as well: that isn't leaving it. (Leaving and locking pause above.)
        let (h2, c) = (h2.clone(), c.downgrade());
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            if let Some(h) = h2.upgrade()
                && !c.upgrade().is_some_and(|c| c.is_mapped())
            {
                h.player.pause();
            }
        });
    });
    // For checking screens on a device: FRIGATECTRL_SHEET=events|date|export|clip.
    if let Ok(sheet) = crate::test_env("FRIGATECTRL_SHEET") {
        let h2 = h.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(3), move || match sheet.as_str() {
            "events" => events_sheet(&h2),
            "date" => date_dialog(&h2),
            "export" => export_dialog(&h2, util::now_f() - 4000.0, util::now_f() - 3900.0),
            "clip" => {
                h2.clip_start.set(Some(h2.tl.center() - 75.0));
                h2.update_clip_bar();
                h2.update_readout();
            }
            _ => {}
        });
    }
    // Start a minute back from now (recordings are written in short segments).
    h.load_data(true);
    h.seek(first, true, false);
    page
}

/// The list of review items in the loaded part of the timeline.
fn events_sheet(h: &Rc<Hist>) {
    let d = adw::Dialog::new();
    d.set_title(t("Events"));
    d.set_content_height(640);
    let col = util::vbox(8);
    util::margins(&col, 0, 0, 12);
    let sub = util::label("", &["caption", "dim-label"]);
    // With large text the button goes under the count instead of past the edge.
    let head = adw::WrapBox::builder().child_spacing(8).line_spacing(4).justify(adw::JustifyMode::Fill).margin_start(20).margin_end(12).build();
    sub.set_hexpand(true);
    head.append(&sub);
    let mark_all = util::icon_text_button("frigate-done-all-symbolic", t("Mark all"), &["flat", "accent"]);
    head.append(&mark_all);
    col.append(&head);
    let filter = Rc::new(Cell::new(0u8));
    let chips_box = util::hbox(8);
    chips_box.set_margin_start(20);
    chips_box.set_margin_end(20);
    let chips = gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).propagate_natural_height(true).child(&chips_box).build();
    col.append(&chips);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("events-list");
    let sw = util::scroll(&list);
    sw.set_vexpand(true);
    col.append(&sw);
    let redraw: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let draw: Rc<dyn Fn()> = {
        let (h, list, sub, mark_all, filter, d, redraw) = (h.clone(), list.clone(), sub.clone(), mark_all.clone(), filter.clone(), d.clone(), redraw.clone());
        Rc::new(move || {
            while let Some(c) = list.first_child() {
                list.remove(&c);
                crate::ui::release::removed(&c);
            }
            let items: Vec<frigate::Review> = h.reviews.borrow().iter().rev().cloned().collect();
            let unseen = items.iter().filter(|r| !r.reviewed).count() as i64;
            sub.set_text(&if unseen > 0 { pf(unseen, "{a0} unreviewed · swipe right to mark reviewed", "{a0} unreviewed · swipe right to mark reviewed", &[("a0", &unseen as &dyn std::fmt::Display)]) } else { t("All caught up").to_string() });
            mark_all.set_visible(unseen > 0);
            let shown: Vec<frigate::Review> = items
                .into_iter()
                .filter(|r| match filter.get() {
                    1 => !r.reviewed,
                    2 => r.is_alert(),
                    _ => true,
                })
                .collect();
            if shown.is_empty() {
                let l = util::label(if filter.get() == 1 { t("Nothing left to review here") } else { t("No events in this part of the timeline") }, &["dim-label"]);
                util::margins(&l, 24, 20, 24);
                list.append(&l);
                return;
            }
            for r in shown {
                list.append(&event_row(&h, &r, &d, redraw.clone()));
            }
        })
    };
    redraw.replace(Some(draw.clone()));
    // The redraw holds itself: let go once the list is closed (release.rs).
    {
        let r = redraw.clone();
        crate::ui::release::on_close(&list, move || {
            r.take();
        });
    }
    for (i, (k, l)) in [("0", t("All")), ("1", t("Unreviewed")), ("2", t("Alerts"))].iter().enumerate() {
        let _ = k;
        let c = util::chip(l, i == 0);
        let (fl, dr, cb) = (filter.clone(), draw.clone(), chips_box.clone());
        c.connect_clicked(move |c| {
            fl.set(i as u8);
            let mut ch = cb.first_child();
            while let Some(w) = ch {
                if let Some(tb) = w.downcast_ref::<gtk::ToggleButton>() {
                    tb.set_active(tb == c);
                }
                ch = w.next_sibling();
            }
            dr();
        });
        chips_box.append(&c);
    }
    let (h2, dr) = (h.clone(), draw.clone());
    mark_all.connect_clicked(move |_| {
        let ids: Vec<String> = h2.reviews.borrow().iter().filter(|r| !r.reviewed).map(|r| r.id.clone()).collect();
        let again = dr.clone();
        h2.mark_reviewed(ids, true, move || again());
        dr();
    });
    draw();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&util::sheet_bar(&d, ""));
    tv.set_content(Some(&col));
    d.set_child(Some(&tv));
    util::present(&d);
}

/// Draws the list again, when it's still there.
fn redraw_later(redraw: &Rc<RefCell<Option<Rc<dyn Fn()>>>>) -> impl Fn() + 'static {
    let redraw = Rc::downgrade(redraw);
    move || {
        if let Some(f) = redraw.upgrade().and_then(|r| r.borrow().clone()) {
            f();
        }
    }
}

fn event_row(h: &Rc<Hist>, r: &frigate::Review, d: &adw::Dialog, redraw: Rc<RefCell<Option<Rc<dyn Fn()>>>>) -> gtk::Widget {
    let row = util::hbox(14);
    row.add_css_class("event-row");
    if r.reviewed {
        row.add_css_class("reviewed");
    }
    let pic = crate::ui::img::picture(true);
    if r.reviewed {
        pic.set_opacity(0.5);
    }
    let thumb = crate::ui::ratio::RatioBox::fixed(104, 58, &pic);
    thumb.add_css_class("event-thumb");
    crate::ui::img::load_into(&pic, r.thumb_path.clone());
    row.append(&thumb);
    let col = util::vbox(3);
    col.set_hexpand(true);
    let mut labels = r.labels.join(", ");
    if labels.is_empty() {
        labels = r.severity.clone();
    }
    let mut c = labels.chars();
    let labels = c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    col.append(&util::lines(&labels, &[if r.reviewed { "dim-label" } else { "heading" }]));
    let dur = r.end.map(|e| format!("{} s", (e - r.start) as i64)).unwrap_or_else(|| t("ongoing").to_string());
    col.append(&util::lines(&f("{a0} · {a1}", &[("a0", &util::fmt_time(r.start, "%a %H:%M:%S") as &dyn std::fmt::Display), ("a1", &dur as &dyn std::fmt::Display)]), &["mono", "caption", "dim-label"]));
    let st = util::hbox(6);
    let cls = if r.reviewed { "inactive-dot" } else if r.is_alert() { "alert-dot" } else { "detection-dot" };
    st.append(&util::dot(cls));
    let sl = util::label(&(if r.is_alert() { t("Alert") } else { t("Detection") }).to_uppercase(), &["ctrl-label", cls]);
    sl.set_wrap(false);
    st.append(&sl);
    col.append(&st);
    row.append(&col);
    // The menu.
    let menu = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(t("More")).css_classes(["flat"]).valign(gtk::Align::Center).build();
    let pop = gtk::Popover::new();
    let pb = util::vbox(2);
    let items: [(&str, &str, u8); 4] = [
        (if r.reviewed { "mail-unread-symbolic" } else { "frigate-done-all-symbolic" }, if r.reviewed { t("Mark unreviewed") } else { t("Mark reviewed") }, 0),
        ("folder-download-symbolic", t("Save clip"), 1),
        ("frigate-share-symbolic", t("Share clip"), 2),
        ("frigate-cloud-upload-symbolic", t("Export on server"), 3),
    ];
    for (icon, label, what) in items {
        let b = util::menu_entry(icon, label);
        let (h2, r2, p2, d2, rd) = (h.clone(), r.clone(), pop.clone(), d.clone(), redraw.clone());
        b.connect_clicked(move |_| {
            p2.popdown();
            let end = r2.end.unwrap_or_else(util::now_f) + 2.0;
            let start = r2.start - h2.preroll;
            match what {
                0 => {
                    h2.mark_reviewed(vec![r2.id.clone()], !r2.reviewed, redraw_later(&rd));
                    if let Some(f) = { let c = rd.borrow().clone(); c } {
                        f();
                    }
                }
                1 => h2.run_clip(start, end, false),
                2 => h2.run_clip(start, end, true),
                _ => {
                    d2.close();
                    h2.ask_export(start, end);
                }
            }
        });
        pb.append(&b);
    }
    pop.set_child(Some(&pb));
    menu.set_popover(Some(&pop));
    row.append(&menu);
    // Tap to play from it (marked reviewed); swipe right to toggle reviewed.
    let (h2, r2, d2) = (h.clone(), r.clone(), d.clone());
    util::clickable(&col, move || {
        d2.close();
        if !r2.reviewed {
            h2.mark_reviewed(vec![r2.id.clone()], true, || {});
        }
        h2.seek_to(r2.start - h2.preroll, true);
    });
    let swipe = gtk::GestureDrag::new();
    swipe.set_propagation_phase(gtk::PropagationPhase::Capture);
    // A touch that was taken away (the lock page, another window) ends the drag too, but no finger was lifted there.
    let cancelled = Rc::new(Cell::new(false));
    let c = cancelled.clone();
    swipe.connect_drag_begin(move |_, _, _| c.set(false));
    let c = cancelled.clone();
    swipe.connect_cancel(move |_, _| c.set(true));
    let (h2, r2, rw) = (h.clone(), r.clone(), row.downgrade());
    swipe.connect_drag_update(move |g, dx, dy| {
        if dx > 12.0 && dx.abs() > dy.abs() * 1.5 {
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(r) = rw.upgrade() {
                r.set_margin_start(dx.min(140.0) as i32);
                r.add_css_class("swiping");
            }
        }
    });
    let rw = row.downgrade();
    swipe.connect_drag_end(move |_, dx, _| {
        if let Some(r) = rw.upgrade() {
            r.set_margin_start(0);
            r.remove_css_class("swiping");
        }
        if dx > 100.0 && !cancelled.get() {
            h2.mark_reviewed(vec![r2.id.clone()], !r2.reviewed, redraw_later(&redraw));
            if let Some(f) = { let c = redraw.borrow().clone(); c } {
                f();
            }
        }
    });
    // The row moves with the finger; measured from the row itself, only half of the way would count.
    let still = util::vbox(0);
    still.append(&row);
    still.add_controller(swipe);
    still.upcast()
}

/// Name and speed of a new server export.
fn export_dialog(h: &Rc<Hist>, start: f64, end: f64) {
    let d = adw::AlertDialog::new(Some(t("Export on the server")), Some(t("Frigate makes an MP4 of this range on the server. It stays there, in the Exports tab and in Frigate's web UI, until you delete it.")));
    let b = util::vbox(12);
    let len = (end - start) as i64;
    b.append(&util::label(
        &f("{a0} · {a1} → {a2} · {a3}:{a4}", &[
            ("a0", &session::pretty(&h.camera) as &dyn std::fmt::Display),
            ("a1", &util::fmt_time(start, "%e %b %H:%M:%S").trim().to_string() as &dyn std::fmt::Display),
            ("a2", &util::fmt_time(end, "%e %b %H:%M:%S").trim().to_string() as &dyn std::fmt::Display),
            ("a3", &(len / 60) as &dyn std::fmt::Display),
            ("a4", &format!("{:02}", len % 60) as &dyn std::fmt::Display),
        ]),
        &["mono"],
    ));
    let name = gtk::Entry::new();
    name.set_max_length(100);
    name.set_placeholder_text(Some(t("Optional")));
    b.append(&util::labelled(t("Name"), &name));
    let row = util::hbox(12);
    let tx = util::vbox(2);
    tx.set_hexpand(true);
    tx.append(&util::label(t("Time-lapse"), &[]));
    tx.append(&util::label(t("25 times faster, for long ranges"), &["caption", "dim-label"]));
    row.append(&tx);
    let tl = gtk::Switch::new();
    tl.set_valign(gtk::Align::Center);
    row.append(&tl);
    b.append(&row);
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Export"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    let h2 = h.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let (n, lapse, cam, h3) = (name.text().trim().to_string(), tl.is_active(), h2.camera.clone(), h2.clone());
        rt::spawn_local(async move {
            let c2 = cam.clone();
            match rt::run(async move { frigate::start_export(&c2, start, end, &n, lapse).await }).await {
                Ok(id) => {
                    h3.clip_start.set(None);
                    h3.update_clip_bar();
                    util::toast(t("Export started. Follow it in the Exports tab"));
                    if let Some(id) = id {
                        crate::ui::exports::watch_bar(&h3.watch_holder, id, cam);
                    }
                }
                Err(e) => util::toast(&f("Export failed: {a0}", &[("a0", &util::err_text(&e) as &dyn std::fmt::Display)])),
            }
        });
    });
    util::present(&d);
}

fn date_dialog(h: &Rc<Hist>) {
    let d = adw::AlertDialog::new(Some(t("Pick date")), None);
    let shown = glib::DateTime::from_unix_local(h.tl.center() as i64).or_else(|_| glib::DateTime::now_local());
    let Ok(shown) = shown else { return };
    let cal = super::month::Month::new(&shown, |d, p| util::fmt_time(d.to_unix() as f64, p), [t("Previous year"), t("Previous month"), t("Next month"), t("Next year")], t("Today"));
    d.set_extra_child(Some(cal.widget()));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Go"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    let h2 = h.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let dt = cal.date();
        let noon = glib::DateTime::from_local(dt.year(), dt.month(), dt.day_of_month(), 12, 0, 0.0).map(|d| d.to_unix() as f64).unwrap_or_else(|_| util::now_f());
        let target = noon.min(util::now_f() - 1800.0);
        let width = h2.tl.widget().width().max(300) as f64;
        h2.tl.set_spp(6.0 * 3600.0 / width);
        h2.seek_to(target, false);
        h2.load_data(false);
    });
    util::present(&d);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: f64, end: f64) -> frigate::Segment {
        frigate::Segment { start, end, motion: 0, duration: end - start }
    }

    #[test]
    fn a_film_that_ends_halfway_is_a_fault() {
        let all = window().length_ms();
        assert_eq!(all, 30_000);
        assert!(stopped_early(4_000, all));
        assert!(!stopped_early(all - 300, all));
        assert!(!stopped_early(0, 0));
        // Up to 15 seconds, or a twentieth of a long film, are no break.
        assert!(stopped_early(84_999, 100_000) && !stopped_early(85_000, 100_000));
        assert!(stopped_early(3_419_999, 3_600_000) && !stopped_early(3_420_000, 3_600_000));
    }

    /// Recordings 100-110 s and 130-150 s, a gap between them, inside the window 100-160.
    fn window() -> Window_ {
        Window_ { start: 100, end: 160, clips: build_clips(&[seg(100.0, 110.0), seg(130.0, 150.0)], 100.0, 160.0) }
    }

    #[test]
    fn time_to_position_skips_gaps() {
        let w = window();
        assert_eq!(w.position_at(100.0), 0);
        assert_eq!(w.position_at(104.5), 4_500);
        // In the gap: the start of the next recording.
        assert_eq!(w.position_at(120.0), 10_000);
        assert_eq!(w.position_at(130.0), 10_000);
        assert_eq!(w.position_at(140.0), 20_000);
        // Before the first recording and after the last one.
        assert_eq!(w.position_at(50.0), 0);
        assert_eq!(w.position_at(155.0), 29_999);
        assert_eq!(Window_ { start: 0, end: 10, clips: vec![] }.position_at(5.0), 0);
    }

    #[test]
    fn position_to_time_and_back() {
        let w = window();
        assert_eq!(w.time_at(0), 100.0);
        assert_eq!(w.time_at(9_999), 109.999);
        // The first millisecond after the gap is the second recording's start.
        assert_eq!(w.time_at(10_000), 130.0);
        assert_eq!(w.time_at(29_000), 149.0);
        // Past the end: the end of the last recording.
        assert_eq!(w.time_at(40_000), 150.0);
        assert_eq!(Window_ { start: 0, end: 10, clips: vec![] }.time_at(5), 0.0);
        for t in [100.0, 103.25, 109.5, 130.0, 141.75, 149.5] {
            assert!((w.time_at(w.position_at(t)) - t).abs() < 0.002, "{t}");
        }
        assert!(w.contains(100.0) && w.contains(120.0) && !w.contains(99.0) && !w.contains(159.5));
        assert!(!Window_ { start: 100, end: 160, clips: vec![] }.contains(120.0));
    }

    #[test]
    fn recordings_are_cut_to_the_window() {
        // One before the window, one over its start, one inside, one over its end, one after it.
        let segs = [seg(0.0, 50.0), seg(90.0, 105.0), seg(110.0, 120.0), seg(155.0, 170.0), seg(170.0, 180.0)];
        let c = build_clips(&segs, 100.0, 160.0);
        assert_eq!(c.iter().map(|c| (c.start, c.dur_ms)).collect::<Vec<_>>(), vec![(100.0, 5_000), (110.0, 10_000), (155.0, 5_000)]);
        // The server's own duration counts when it gives one (a recording shorter than its span).
        let short = frigate::Segment { start: 110.0, end: 120.0, motion: 0, duration: 8.5 };
        assert_eq!(build_clips(&[short], 100.0, 160.0)[0].dur_ms, 8_500);
        // No duration, or a broken one: the span.
        let odd = frigate::Segment { start: 110.0, end: 120.0, motion: 0, duration: f64::NAN };
        assert_eq!(build_clips(&[odd], 100.0, 160.0)[0].dur_ms, 10_000);
        assert!(build_clips(&[seg(110.0, 110.0)], 100.0, 160.0).is_empty());
    }
}
