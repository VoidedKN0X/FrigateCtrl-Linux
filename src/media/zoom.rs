// SPDX-License-Identifier: GPL-3.0-only
//! Pinch to zoom (up to 8×), drag to pan while zoomed, double-tap to zoom in on a spot or back out
//! (VideoSurface.kt). Single-finger drags pass through when not zoomed.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

pub const MAX_ZOOM: f64 = 8.0;

#[derive(Clone)]
pub struct Zoom(Rc<Inner>);

struct Inner {
    sw: gtk::ScrolledWindow,
    child: gtk::Widget,
    scale: Cell<f64>,
    listeners: std::cell::RefCell<Vec<std::rc::Rc<dyn Fn(f64)>>>,
}

impl Zoom {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Zoom {
        let sw = gtk::ScrolledWindow::new();
        sw.set_policy(gtk::PolicyType::External, gtk::PolicyType::External);
        sw.set_kinetic_scrolling(false);
        sw.set_overflow(gtk::Overflow::Hidden);
        sw.set_child(Some(child));
        child.set_hexpand(true);
        child.set_vexpand(true);
        let z = Zoom(Rc::new(Inner { sw: sw.clone(), child: child.clone().upcast(), scale: Cell::new(1.0), listeners: Default::default() }));
        // Pinch.
        let g = gtk::GestureZoom::new();
        let start = Rc::new(Cell::new(1.0));
        let (z1, s1) = (z.clone(), start.clone());
        g.connect_begin(move |_, _| s1.set(z1.scale()));
        let (z2, s2) = (z.clone(), start.clone());
        g.connect_scale_changed(move |g, s| {
            let (cx, cy) = g.bounding_box_center().unwrap_or((0.0, 0.0));
            z2.set_scale((s2.get() * s).clamp(1.0, MAX_ZOOM), cx, cy);
        });
        sw.add_controller(g);
        // Drag to pan while zoomed.
        let d = gtk::GestureDrag::new();
        let origin = Rc::new(Cell::new((0.0, 0.0)));
        let (z3, o3) = (z.clone(), origin.clone());
        d.connect_drag_begin(move |d, _, _| {
            if z3.zoomed() {
                o3.set((z3.0.sw.hadjustment().value(), z3.0.sw.vadjustment().value()));
            } else {
                d.set_state(gtk::EventSequenceState::Denied);
            }
        });
        let (z4, o4) = (z.clone(), origin);
        d.connect_drag_update(move |d, dx, dy| {
            if !z4.zoomed() {
                return;
            }
            d.set_state(gtk::EventSequenceState::Claimed);
            let (ox, oy) = o4.get();
            z4.0.sw.hadjustment().set_value(ox - dx);
            z4.0.sw.vadjustment().set_value(oy - dy);
        });
        sw.add_controller(d);
        // Double-tap.
        let c = gtk::GestureClick::new();
        let z5 = z.clone();
        c.connect_pressed(move |_, n, x, y| {
            if n == 2 {
                if z5.zoomed() { z5.reset() } else { z5.set_scale(2.5, x, y) }
            }
        });
        sw.add_controller(c);
        z
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.0.sw
    }

    pub fn scale(&self) -> f64 {
        self.0.scale.get()
    }

    pub fn zoomed(&self) -> bool {
        self.scale() > 1.01
    }

    pub fn on_change(&self, f: impl Fn(f64) + 'static) {
        self.0.listeners.borrow_mut().push(std::rc::Rc::new(f));
    }

    /// Zooms to `s`, keeping the point (x, y) of the view where it is.
    pub fn set_scale(&self, s: f64, x: f64, y: f64) {
        let old = self.scale();
        let (w, h) = (self.0.sw.width() as f64, self.0.sw.height() as f64);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.0.scale.set(s);
        if s <= 1.01 {
            self.0.scale.set(1.0);
            self.0.child.set_size_request(-1, -1);
        } else {
            self.0.child.set_size_request((w * s) as i32, (h * s) as i32);
        }
        let (ha, va) = (self.0.sw.hadjustment(), self.0.sw.vadjustment());
        let hx = (ha.value() + x) * s / old - x;
        let vy = (va.value() + y) * s / old - y;
        // The new size only applies after the next layout: until then the bars would hold it back to the old one.
        for (a, v, side) in [(ha, hx, w), (va, vy, h)] {
            a.set_upper((side * self.scale()).max(side));
            a.set_value(v);
        }
        let held = self.0.listeners.borrow().clone();
        for f in held.iter() {
            f(self.scale());
        }
    }

    pub fn reset(&self) {
        self.set_scale(1.0, 0.0, 0.0);
    }
}
