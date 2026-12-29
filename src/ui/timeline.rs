// SPDX-License-Identifier: GPL-3.0-only
//! The scrubbing timeline (Timeline.kt): a fixed playhead in the middle; drag to move through time,
//! pinch to zoom (down to fractions of a second), fling for long jumps, tap to jump to a spot.
//! Recordings, motion and review items (alerts and detections) are drawn under it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::frigate::{Review, Segment};
use crate::ui::util;

/// Seconds-per-pixel limits: ~20 s across a phone screen up to ~2 days.
pub const MIN_SPP: f64 = 0.02;
pub const MAX_SPP: f64 = 160.0;

const STEPS: [(f64, f64); 18] = [
    (1.0, 0.2), (2.0, 0.5), (5.0, 1.0), (10.0, 2.0), (15.0, 5.0), (30.0, 5.0), (60.0, 10.0), (120.0, 30.0), (300.0, 60.0),
    (600.0, 120.0), (900.0, 300.0), (1800.0, 300.0), (3600.0, 600.0), (7200.0, 1800.0), (10800.0, 3600.0), (21600.0, 3600.0), (43200.0, 10800.0), (86400.0, 21600.0),
];

fn pick_step(spp: f64) -> (f64, f64) {
    STEPS.iter().copied().find(|s| s.0 / spp >= 120.0).unwrap_or(STEPS[STEPS.len() - 1])
}

#[derive(Default)]
struct Callbacks {
    start: Option<std::rc::Rc<dyn Fn()>>,
    scrub: Option<std::rc::Rc<dyn Fn(f64)>>,
    end: Option<std::rc::Rc<dyn Fn(f64)>>,
    zoom: Option<std::rc::Rc<dyn Fn()>>,
}

pub struct Inner {
    pub area: gtk::DrawingArea,
    center: Cell<f64>,
    spp: Cell<f64>,
    interacting: Cell<bool>,
    segments: RefCell<Vec<Segment>>,
    reviews: RefCell<Vec<Review>>,
    selection: Cell<Option<(f64, f64)>>,
    haptics: Cell<bool>,
    cb: RefCell<Callbacks>,
    fling: Cell<u64>,
    last_tick: Cell<(i64, i64)>,
}

#[derive(Clone)]
pub struct Timeline(pub Rc<Inner>);

fn now() -> f64 {
    util::now_f()
}

fn tz_offset(t0: f64) -> f64 {
    glib::DateTime::from_unix_local(t0 as i64).map(|d| d.utc_offset().as_seconds() as f64).unwrap_or(0.0)
}

impl Timeline {
    pub fn new(center: f64, spp: f64) -> Timeline {
        let area = gtk::DrawingArea::new();
        area.set_content_height(92);
        area.set_hexpand(true);
        area.add_css_class("timeline");
        let tl = Timeline(Rc::new(Inner {
            area: area.clone(),
            center: Cell::new(center),
            spp: Cell::new(spp.clamp(MIN_SPP, MAX_SPP)),
            interacting: Cell::new(false),
            segments: RefCell::new(vec![]),
            reviews: RefCell::new(vec![]),
            selection: Cell::new(None),
            haptics: Cell::new(true),
            cb: RefCell::new(Callbacks::default()),
            fling: Cell::new(0),
            last_tick: Cell::new((i64::MIN, 0)),
        }));
        let w = Rc::downgrade(&tl.0);
        area.set_draw_func(move |a, cr, width, height| {
            if let Some(i) = w.upgrade() {
                Timeline(i).draw(a, cr, width as f64, height as f64);
            }
        });
        tl.gestures();
        tl
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.0.area
    }
    pub fn center(&self) -> f64 {
        self.0.center.get()
    }
    pub fn spp(&self) -> f64 {
        self.0.spp.get()
    }
    pub fn interacting(&self) -> bool {
        self.0.interacting.get()
    }
    pub fn set_center(&self, t0: f64) {
        self.0.center.set(t0);
        self.0.area.queue_draw();
    }
    pub fn set_spp(&self, spp: f64) {
        self.0.spp.set(spp.clamp(MIN_SPP, MAX_SPP));
        self.0.area.queue_draw();
        if let Some(f) = { let c = self.0.cb.borrow().zoom.clone(); c } {
            f();
        }
    }
    pub fn set_data(&self, segments: Vec<Segment>, reviews: Vec<Review>) {
        self.0.segments.replace(segments);
        self.0.reviews.replace(reviews);
        self.0.area.queue_draw();
    }
    pub fn set_selection(&self, s: Option<(f64, f64)>) {
        self.0.selection.set(s);
        self.0.area.queue_draw();
    }
    pub fn set_haptics(&self, on: bool) {
        self.0.haptics.set(on);
    }
    pub fn on_scrub_start(&self, f: impl Fn() + 'static) {
        self.0.cb.borrow_mut().start = Some(std::rc::Rc::new(f));
    }
    pub fn on_scrub(&self, f: impl Fn(f64) + 'static) {
        self.0.cb.borrow_mut().scrub = Some(std::rc::Rc::new(f));
    }
    pub fn on_scrub_end(&self, f: impl Fn(f64) + 'static) {
        self.0.cb.borrow_mut().end = Some(std::rc::Rc::new(f));
    }
    pub fn on_zoom(&self, f: impl Fn() + 'static) {
        self.0.cb.borrow_mut().zoom = Some(std::rc::Rc::new(f));
    }

    fn move_to(&self, t0: f64) {
        let t0 = t0.clamp(now() - 31.0 * 86400.0, now());
        self.0.center.set(t0);
        // A light tick each time a labelled mark passes under the playhead.
        let step = pick_step(self.spp()).0;
        let idx = (t0 / step).floor() as i64;
        let ms = glib::monotonic_time() / 1000;
        let (last, at) = self.0.last_tick.get();
        if self.0.haptics.get() && last != i64::MIN && idx != last && ms - at > 45 {
            util::haptic_tick();
            self.0.last_tick.set((idx, ms));
        } else {
            self.0.last_tick.set((idx, at));
        }
        self.0.area.queue_draw();
        if let Some(f) = { let c = self.0.cb.borrow().scrub.clone(); c } {
            f(t0);
        }
    }

    fn begin(&self) {
        self.0.fling.set(self.0.fling.get() + 1);
        self.0.interacting.set(true);
        self.0.last_tick.set(((self.center() / pick_step(self.spp()).0).floor() as i64, 0));
        if let Some(f) = { let c = self.0.cb.borrow().start.clone(); c } {
            f();
        }
    }

    fn finish(&self) {
        self.0.interacting.set(false);
        if let Some(f) = { let c = self.0.cb.borrow().end.clone(); c } {
            f(self.center());
        }
    }

    fn gestures(&self) {
        let area = &self.0.area;
        // Drag to scrub (and tap to jump).
        let drag = gtk::GestureDrag::new();
        let last_dx = Rc::new(Cell::new(0.0));
        let travelled = Rc::new(Cell::new(0.0));
        let pinched = Rc::new(Cell::new(false));
        let (me, ld, tr, pn) = (self.clone(), last_dx.clone(), travelled.clone(), pinched.clone());
        // (The finger isn't taken when it goes down, only when it moves: otherwise a second one couldn't make it a pinch.)
        drag.connect_drag_begin(move |_, _, _| {
            ld.set(0.0);
            tr.set(0.0);
            pn.set(false);
            me.begin();
        });
        let (me, ld, tr, pn) = (self.clone(), last_dx.clone(), travelled.clone(), pinched.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            if pn.get() {
                return;
            }
            crate::ui::aside::any(g, dx, dy);
            let d = dx - ld.get();
            ld.set(dx);
            // (Up or down isn't a tap either.)
            tr.set((tr.get() + d.abs()).max(dy.abs()));
            me.move_to(me.center() - d * me.spp());
        });
        let (me, tr, pn) = (self.clone(), travelled.clone(), pinched.clone());
        drag.connect_drag_end(move |g, _, _| {
            if !pn.get() && tr.get() < 8.0 {
                // A tap: jump to the tapped time.
                if let Some((x, _)) = g.start_point() {
                    let w = me.0.area.width() as f64;
                    me.move_to(me.center() + (x - w / 2.0) * me.spp());
                }
                me.finish();
            }
        });
        // The page or the phone took the finger instead (swiping back, scrolling, going home): the timeline lets go too.
        let (me, pn) = (self.clone(), pinched.clone());
        drag.connect_cancel(move |_, _| {
            // (drag_end still comes after this: it isn't a tap. And what the swipe has just set going stops.)
            me.0.fling.set(me.0.fling.get() + 1);
            if !pn.replace(true) {
                me.finish();
            }
        });
        area.add_controller(drag.clone());
        // Fling for long jumps.
        let swipe = gtk::GestureSwipe::new();
        let (me, tr, pn) = (self.clone(), travelled.clone(), pinched.clone());
        swipe.connect_swipe(move |_, vx, _| {
            if pn.get() || tr.get() < 8.0 {
                return;
            }
            if vx.abs() < 400.0 {
                // (Finished: a cancel right after it doesn't do it again.)
                pn.set(true);
                me.finish();
                return;
            }
            let n = me.0.fling.get() + 1;
            me.0.fling.set(n);
            let me2 = me.clone();
            let v = Rc::new(Cell::new(vx));
            let last = Rc::new(Cell::new(glib::monotonic_time()));
            me.0.area.add_tick_callback(move |_, clock| {
                if me2.0.fling.get() != n {
                    return glib::ControlFlow::Break;
                }
                let t = clock.frame_time();
                let dt = (t - last.get()) as f64 / 1e6;
                last.set(t);
                let vel = v.get() * (-dt * 3.2).exp();
                v.set(vel);
                me2.move_to(me2.center() - vel * dt * me2.spp());
                if vel.abs() < 30.0 {
                    me2.finish();
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        });
        area.add_controller(swipe.clone());
        swipe.group_with(&drag);
        // Pinch to zoom.
        let zoom = gtk::GestureZoom::new();
        let base = Rc::new(Cell::new(1.0));
        let (me, b2, pn) = (self.clone(), base.clone(), pinched.clone());
        zoom.connect_begin(move |_, _| {
            pn.set(true);
            b2.set(me.spp());
        });
        let (me, b2) = (self.clone(), base.clone());
        zoom.connect_scale_changed(move |_, s| {
            if s > 0.0 {
                me.set_spp(b2.get() / s);
            }
        });
        let me = self.clone();
        zoom.connect_end(move |_, _| me.finish());
        area.add_controller(zoom);
        // Mouse wheel: scroll to move, ctrl+scroll to zoom.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let me = self.clone();
        scroll.connect_scroll(move |c, dx, dy| {
            if c.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                me.set_spp(me.spp() * if dy > 0.0 { 1.25 } else { 0.8 });
            } else {
                me.begin();
                me.move_to(me.center() + (dx + dy) * 40.0 * me.spp());
                me.finish();
            }
            glib::Propagation::Stop
        });
        area.add_controller(scroll);
    }

    fn draw(&self, a: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64) {
        let fg = a.color();
        let [rec, motion, detection, alert] = crate::theme::status_colors();
        let set = |c: &gtk::gdk::RGBA, alpha: f64| cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64 * alpha);
        let spp = self.spp();
        let center = self.center();
        let t0 = center - (w / 2.0) * spp;
        let t1 = center + (w / 2.0) * spp;
        let x = |t: f64| (t - t0) / spp;
        let label_band = 16.0;
        let review_top = 22.0;
        let review_h = 10.0;
        let rec_top = 36.0;
        let rec_h = h - rec_top - 8.0;
        // The future, shaded.
        let n = now();
        if n < t1 {
            set(&fg, 0.06);
            cr.rectangle(x(n), 0.0, w - x(n), h);
            let _ = cr.fill();
        }
        // Ticks and labels.
        let (major, minor) = pick_step(spp);
        let tz = tz_offset(center);
        let every = (major / minor).round() as i64;
        let mut k = ((t0 + tz) / minor).floor() as i64;
        let layout = a.create_pango_layout(None);
        let mut font = gtk::pango::FontDescription::from_string("monospace 7.5");
        loop {
            let t = k as f64 * minor - tz;
            if t > t1 + major {
                break;
            }
            let px = x(t);
            if k.rem_euclid(every) == 0 {
                set(&fg, 0.25);
                cr.set_line_width(1.0);
                cr.move_to(px + 0.5, label_band);
                cr.line_to(px + 0.5, h);
                let _ = cr.stroke();
                let local = ((k as f64 * minor).round() as i64).rem_euclid(86400);
                let midnight = local == 0;
                let text = if midnight {
                    util::fmt_time(t, "%a %e")
                } else if major < 60.0 {
                    util::fmt_time(t, "%H:%M:%S")
                } else {
                    util::fmt_time(t, "%H:%M")
                };
                font.set_weight(if midnight { gtk::pango::Weight::Semibold } else { gtk::pango::Weight::Normal });
                layout.set_font_description(Some(&font));
                layout.set_text(text.trim());
                let (lw, _) = layout.pixel_size();
                set(&fg, if midnight { 1.0 } else { 0.6 });
                cr.move_to(px - lw as f64 / 2.0, 1.0);
                pangocairo_show(cr, &layout);
            } else {
                set(&fg, 0.18);
                cr.set_line_width(1.0);
                cr.move_to(px + 0.5, label_band + 2.0);
                cr.line_to(px + 0.5, label_band + 7.0);
                let _ = cr.stroke();
            }
            k += 1;
        }
        // Recordings (merged when the gap is small) and motion.
        let segs = self.0.segments.borrow();
        let first = segs.partition_point(|s| s.end < t0);
        let max_motion = segs.iter().map(|s| s.motion).max().unwrap_or(1).max(1) as f64;
        let mut cov: Option<(f64, f64)> = None;
        let flush = |c: Option<(f64, f64)>| {
            if let Some((a0, b0)) = c {
                let (a, b) = (x(a0).max(0.0), x(b0).min(w));
                if b > a {
                    set(&rec, 0.30);
                    round_rect(cr, a, rec_top, (b - a).max(1.0), rec_h, 3.0);
                    let _ = cr.fill();
                }
            }
        };
        for s in &segs[first..] {
            if s.start > t1 {
                break;
            }
            match cov {
                Some((a0, e)) if s.start - e <= 2.5 => cov = Some((a0, s.end)),
                c => {
                    flush(c);
                    cov = Some((s.start, s.end));
                }
            }
        }
        flush(cov);
        for s in &segs[first..] {
            if s.start > t1 {
                break;
            }
            if s.motion <= 0 {
                continue;
            }
            let (a, b) = (x(s.start), x(s.end));
            let bh = rec_h * (0.25 + 0.75 * (s.motion as f64 / max_motion));
            set(&motion, 0.75);
            cr.rectangle(a, rec_top + rec_h - bh, (b - a - 0.5).max(1.0), bh);
            let _ = cr.fill();
        }
        // Review items.
        for r in self.0.reviews.borrow().iter() {
            let (rs, re) = (r.start, r.end.unwrap_or(n));
            if re < t0 || rs > t1 {
                continue;
            }
            let a = x(rs);
            let b = (a + 3.0).max(x(re));
            set(if r.is_alert() { &alert } else { &detection }, 1.0);
            round_rect(cr, a, review_top, b - a, review_h, review_h / 2.0);
            let _ = cr.fill();
        }
        // The clip being chosen.
        if let Some((a0, b0)) = self.0.selection.get() {
            let accent = crate::theme::accent_rgba();
            let a = x(a0.min(b0)).clamp(0.0, w);
            let b = x(a0.max(b0)).clamp(0.0, w);
            set(&accent, 0.22);
            cr.rectangle(a, label_band, (b - a).max(2.0), h - label_band);
            let _ = cr.fill();
            set(&accent, 1.0);
            cr.set_line_width(2.0);
            for px in [a, b] {
                cr.move_to(px, label_band);
                cr.line_to(px, h);
            }
            let _ = cr.stroke();
        }
        // The playhead.
        let cx = (w / 2.0).floor() + 0.5;
        set(&fg, 1.0);
        cr.set_line_width(2.0);
        cr.move_to(cx, label_band - 2.0);
        cr.line_to(cx, h);
        let _ = cr.stroke();
        cr.move_to(cx - 6.0, label_band - 4.0);
        cr.line_to(cx + 6.0, label_band - 4.0);
        cr.line_to(cx, label_band + 4.0);
        cr.close_path();
        let _ = cr.fill();
    }
}

fn round_rect(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
    cr.close_path();
}

fn pangocairo_show(cr: &gtk::cairo::Context, layout: &gtk::pango::Layout) {
    pangocairo::functions::show_layout(cr, layout);
}

/// Human label for how much time the timeline spans.
pub fn zoom_label(span: f64) -> String {
    if span < 120.0 {
        format!("{} s", span as i64)
    } else if span < 7200.0 {
        format!("{} min", (span / 60.0) as i64)
    } else {
        format!("{} h", util::fmt1(span / 3600.0))
    }
}
