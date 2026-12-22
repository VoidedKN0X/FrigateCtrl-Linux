// SPDX-License-Identifier: GPL-3.0-only
//! Pictures from the Frigate server (RemoteImage.kt): snapshots, thumbnails and preview frames,
//! fetched with the login. Camera pictures are kept in memory only, never on disk, and are
//! forgotten on logout and while the app is locked. Snapshots can refresh on a timer while shown.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::rt;

/// At most this many decoded bytes of pictures stay in memory (a count alone could mean hundreds of
/// megabytes with full-size snapshots).
const MEMORY_BYTES: usize = 24 << 20;

thread_local! {
    static MEM: RefCell<(HashMap<String, gdk::Texture>, VecDeque<String>, usize)> = RefCell::new((HashMap::new(), VecDeque::new(), 0));
}

fn size_of(t: &gdk::Texture) -> usize {
    (t.width().max(0) as usize) * (t.height().max(0) as usize) * 4
}

fn remember(url: &str, tex: &gdk::Texture) {
    let size = size_of(tex);
    if size > MEMORY_BYTES / 4 {
        return;
    }
    MEM.with(|m| {
        let (map, order, bytes) = &mut *m.borrow_mut();
        if let Some(old) = map.insert(url.to_string(), tex.clone()) {
            *bytes -= size_of(&old);
        }
        *bytes += size;
        order.retain(|u| u != url);
        order.push_back(url.to_string());
        while *bytes > MEMORY_BYTES {
            let Some(old) = order.pop_front() else { break };
            if let Some(t) = map.remove(&old) {
                *bytes -= size_of(&t);
            }
        }
    });
}

pub fn cached(path: &str) -> Option<gdk::Texture> {
    MEM.with(|m| m.borrow().0.get(path).cloned())
}

/// The picture at `path` on the server (from memory when `cache` and already loaded).
pub async fn texture(path: String, cache: bool) -> Option<gdk::Texture> {
    if cache {
        if let Some(t) = cached(&path) {
            return Some(t);
        }
    }
    let p = path.clone();
    // At most a few pictures at a time: a server with hundreds of cameras must not open hundreds of
    // connections at once (that ran out of file descriptors).
    static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
    // Fetched AND decoded away from the window's thread: six cameras' new pictures decoded there
    // one after the other were one frame of 158 ms in the middle of a scroll.
    let tex = rt::run(async move {
        let _turn = GATE.acquire().await.ok()?;
        let bytes = crate::api::api().bytes(&p).await?;
        tokio::task::spawn_blocking(move || crate::media::webp::texture(&bytes)).await.ok().flatten()
    })
    .await?;
    if cache {
        remember(&path, &tex);
    }
    Some(tex)
}

/// Loads `path` into `pic` when it arrives (if the picture is still around).
pub fn load_into(pic: &gtk::Picture, path: Option<String>) {
    let Some(path) = path else { return };
    if let Some(t) = cached(&path) {
        pic.set_paintable(Some(&t));
        return;
    }
    let weak = pic.downgrade();
    rt::spawn_local(async move {
        if let Some(t) = texture(path, true).await {
            if let Some(p) = weak.upgrade() {
                p.set_paintable(Some(&t));
            }
        }
    });
}

/// Keeps `pic` showing `path`, fetched again every `every_ms` while it's on screen (0 = once).
/// `on_texture` sees each new picture (its size, for example).
pub fn refreshing(pic: &gtk::Picture, path: String, every_ms: u64, on_texture: Option<Rc<dyn Fn(&gdk::Texture)>>) {
    let weak = pic.downgrade();
    let busy = Rc::new(std::cell::Cell::new(false));
    let fetch: Rc<dyn Fn()> = {
        let (weak, busy, path, on_texture) = (weak.clone(), busy.clone(), path.clone(), on_texture.clone());
        Rc::new(move || {
            if busy.get() || crate::ui::lock::is_locked() {
                return;
            }
            let Some(p) = weak.upgrade() else { return };
            if !p.is_mapped() && p.paintable().is_some() {
                return;
            }
            // Behind another app or on a locked phone: nobody sees it.
            if p.paintable().is_some() && p.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_suspended()) {
                return;
            }
            busy.set(true);
            let (weak, busy, path, on_texture) = (weak.clone(), busy.clone(), path.clone(), on_texture.clone());
            rt::spawn_local(async move {
                let t = texture(path, false).await;
                busy.set(false);
                if let (Some(t), Some(p)) = (t, weak.upgrade()) {
                    if let Some(f) = &on_texture {
                        f(&t);
                    }
                    p.set_paintable(Some(&t));
                }
            });
        })
    };
    fetch();
    if every_ms > 0 {
        // The timer runs only while the picture is on screen (no wake-ups behind a hidden window or
        // another page).
        let timer: Rc<std::cell::RefCell<Option<glib::SourceId>>> = Rc::default();
        let start = {
            let (timer, fetch, weak) = (timer.clone(), fetch.clone(), weak.clone());
            move || {
                if timer.borrow().is_some() {
                    return;
                }
                let (f, w) = (fetch.clone(), weak.clone());
                let t2 = timer.clone();
                let id = glib::timeout_add_local(std::time::Duration::from_millis(every_ms), move || {
                    if w.upgrade().is_none() {
                        t2.borrow_mut().take();
                        return glib::ControlFlow::Break;
                    }
                    f();
                    glib::ControlFlow::Continue
                });
                timer.replace(Some(id));
            }
        };
        // On screen: mapped and FrigateCtrl not behind another app (crate::ui::util::on_screen).
        let f = fetch.clone();
        crate::ui::util::on_screen(pic, move |on| {
            if on {
                f();
                start();
            } else if let Some(id) = timer.borrow_mut().take() {
                id.remove();
            }
        });
    }
}

/// A picture that fills its room, cropped (Cover) or whole (Contain).
pub fn picture(cover: bool) -> gtk::Picture {
    let pic = gtk::Picture::new();
    pic.set_content_fit(if cover { gtk::ContentFit::Cover } else { gtk::ContentFit::Contain });
    pic.set_can_shrink(true);
    pic.set_hexpand(true);
    pic.set_vexpand(true);
    pic
}

/// Logged out or locked: no camera pictures stay in memory.
pub fn clear() {
    MEM.with(|m| {
        let (map, order, bytes) = &mut *m.borrow_mut();
        map.clear();
        order.clear();
        *bytes = 0;
    });
}
