// SPDX-License-Identifier: GPL-3.0-only
//! Pictures from Frigate: JPEG and PNG straight into GTK, WebP (review thumbnails, preview frames)
//! through the phone's own libwebp, so no image library is bundled.

use gtk::{gdk, glib};

unsafe extern "C" {
    fn WebPDecodeRGBA(data: *const u8, size: usize, width: *mut i32, height: *mut i32) -> *mut u8;
    fn WebPFree(ptr: *mut std::ffi::c_void);
}

pub fn is_webp(b: &[u8]) -> bool {
    b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP"
}

fn decode_webp(b: &[u8]) -> Option<gdk::Texture> {
    let (mut w, mut h) = (0i32, 0i32);
    // SAFETY: libwebp reads `b` within its length and returns a malloc'd RGBA buffer of w*h*4 bytes
    // (or null), which is copied and then freed with WebPFree.
    unsafe {
        let p = WebPDecodeRGBA(b.as_ptr(), b.len(), &mut w, &mut h);
        if p.is_null() || w <= 0 || h <= 0 {
            return None;
        }
        let len = (w as usize) * (h as usize) * 4;
        let data = std::slice::from_raw_parts(p, len).to_vec();
        WebPFree(p as *mut _);
        Some(gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(data), w as usize * 4).upcast())
    }
}

use gtk::prelude::*;

/// A texture from JPEG, PNG or WebP bytes. (Only of a kind and a size that may be opened.)
pub fn texture(b: &[u8]) -> Option<gdk::Texture> {
    if !crate::picsize::sent_opens(b) {
        return None;
    }
    if is_webp(b) {
        return decode_webp(b);
    }
    gdk::Texture::from_bytes(&glib::Bytes::from(b)).ok()
}

/// Bytes a notification can show: JPEG/PNG as they are, WebP turned into PNG.
pub fn to_texture_bytes(b: &[u8]) -> Option<Vec<u8>> {
    let t = texture(b)?;
    Some(if is_webp(b) { t.save_to_png_bytes().to_vec() } else { b.to_vec() })
}
