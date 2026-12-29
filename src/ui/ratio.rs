// SPDX-License-Identifier: GPL-3.0-only
//! A box that keeps its child at a fixed width-to-height ratio (16:9 for camera pictures): as wide
//! as it's given, and as tall as that ratio asks (Compose's aspectRatio modifier).

use std::cell::Cell;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct RatioBox {
        pub ratio: Cell<f64>,
        /// Fill the height it's given instead (landscape video).
        pub fill: Cell<bool>,
        /// A fixed width (thumbnails), 0 for as wide as it's given.
        pub width: Cell<i32>,
        /// Never higher than this (the picture gets narrower, its shape stays), 0 for no limit.
        pub most: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RatioBox {
        const NAME: &'static str = "FrigateRatioBox";
        type Type = super::RatioBox;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for RatioBox {
        fn dispose(&self) {
            while let Some(c) = self.obj().first_child() {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for RatioBox {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let r = self.ratio.get().max(0.1);
            if orientation == gtk::Orientation::Horizontal {
                if self.fill.get() {
                    return (0, 0, -1, -1);
                }
                let fw = self.width.get();
                if fw > 0 {
                    return (fw, fw, -1, -1);
                }
                // Any width; natural is what the child would like.
                let nat = self.obj().first_child().map(|c| c.measure(orientation, -1).1).unwrap_or(0);
                let nat = if self.most.get() > 0 { (self.most.get() as f64 * r).round() as i32 } else { nat };
                (0, nat.max(0), -1, -1)
            } else if self.fill.get() {
                (0, 0, -1, -1)
            } else {
                let fw = self.width.get();
                let w = if fw > 0 { fw } else if for_size > 0 { for_size } else { 320 };
                let h = (w as f64 / r).round() as i32;
                let h = if fw == 0 && self.most.get() > 0 { h.min(self.most.get()) } else { h };
                (h, h, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(c) = self.obj().first_child() {
                c.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    pub struct RatioBox(ObjectSubclass<imp::RatioBox>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl RatioBox {
    pub fn new(ratio: f64, child: &impl IsA<gtk::Widget>) -> RatioBox {
        let b: RatioBox = glib::Object::new();
        b.imp().ratio.set(ratio);
        b.set_overflow(gtk::Overflow::Hidden);
        child.set_parent(&b);
        b
    }

    /// Exactly `w` by `h` (thumbnails), whatever the picture's own size.
    pub fn fixed(w: i32, h: i32, child: &impl IsA<gtk::Widget>) -> RatioBox {
        let b = RatioBox::new(w as f64 / h as f64, child);
        b.imp().width.set(w);
        b.set_halign(gtk::Align::Start);
        b.set_valign(gtk::Align::Center);
        b
    }

    pub fn set_ratio(&self, r: f64) {
        self.imp().ratio.set(r);
        self.queue_resize();
    }

    /// Take whatever room it's given (landscape), or keep the ratio.
    pub fn set_fill(&self, on: bool) {
        self.imp().fill.set(on);
        self.set_vexpand(on);
        self.queue_resize();
    }

    /// Never higher than what `page` shows at once, less `under()`: with the phone on its side the
    /// picture was higher than the window, and one that takes the finger itself left nothing to scroll by.
    pub fn fit_height(&self, page: &gtk::ScrolledWindow, under: impl Fn() -> i32 + 'static) {
        self.set_halign(gtk::Align::Center);
        let me = self.downgrade();
        let set = move |a: &gtk::Adjustment| {
            let (Some(me), free) = (me.upgrade(), a.page_size() as i32) else { return };
            let most = (free - under()).max(80);
            if free > 0 && me.imp().most.replace(most) != most {
                me.queue_resize();
            }
        };
        let a = page.vadjustment();
        set(&a);
        let set = std::rc::Rc::new(set);
        a.connect_page_size_notify(move |a| {
            // After the layout that told the new height, not inside it.
            let (set, a) = (set.clone(), a.clone());
            glib::idle_add_local_once(move || set(&a));
        });
    }

    pub fn set_child(&self, child: Option<&impl IsA<gtk::Widget>>) {
        while let Some(c) = self.first_child() {
            c.unparent();
        }
        if let Some(c) = child {
            c.set_parent(self);
        }
    }

    pub fn child(&self) -> Option<gtk::Widget> {
        self.first_child()
    }
}
