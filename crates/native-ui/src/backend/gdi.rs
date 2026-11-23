// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! GDI backend: persistent double buffer, brush/font/image caches.
//!
//! This is the only module that talks to Win32 drawing APIs. It is deliberately
//! stateful: brushes, fonts and converted image pixels are cached for the
//! lifetime of the window, so a frame reuses them instead of recreating GDI
//! objects.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::hash::{Hash, Hasher};

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS,
    DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW,
    Ellipse, FillRect, GRADIENT_FILL_RECT_V, GRADIENT_RECT, GetStockObject, GradientFill,
    HALFTONE, HBRUSH, HBITMAP, HDC, HFONT, HGDIOBJ, IntersectClipRect, NULL_PEN, OUT_DEFAULT_PRECIS,
    RestoreDC, SRCCOPY, SaveDC, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor,
    StretchDIBits, TRANSPARENT, TRIVERTEX,
};
use windows::core::PCWSTR;

use crate::backend::{Canvas, FontFace, ImageData, ImageId, TextAlign, TextStyle};
use crate::color::Color;
use crate::geometry::{PxRect, Rect, Size};

/// Upper bound for converted image pixels (same budget as the player).
const IMAGE_CACHE_BUDGET: usize = 16 * 1024 * 1024;

/// Cached GDI objects, owned for the lifetime of the window.
pub struct GdiResources {
    brushes: HashMap<u32, HBRUSH>,
    fonts: HashMap<FontKey, HFONT>,
    images: HashMap<u64, CachedImage>,
    image_order: VecDeque<u64>,
    image_bytes: usize,
    /// Reused UTF-16 buffer for `DrawTextW`, so text drawing does not allocate.
    text_buf: Vec<u16>,
}

impl Default for GdiResources {
    fn default() -> Self {
        Self::new()
    }
}

impl GdiResources {
    pub fn new() -> Self {
        Self {
            brushes: HashMap::new(),
            fonts: HashMap::new(),
            images: HashMap::new(),
            image_order: VecDeque::new(),
            image_bytes: 0,
            text_buf: Vec::new(),
        }
    }

    fn brush(&mut self, color: Color) -> HBRUSH {
        let key = color.to_colorref();
        if let Some(brush) = self.brushes.get(&key) {
            return *brush;
        }
        let brush = unsafe { CreateSolidBrush(COLORREF(key)) };
        self.brushes.insert(key, brush);
        brush
    }

    fn font(&mut self, style: &TextStyle, size_px: i32, family: &str) -> HFONT {
        let key = FontKey {
            size_px,
            weight: style.weight.to_windows(),
            italic: style.italic,
            glyph: matches!(style.face, FontFace::Glyph),
            family_hash: hash_str(family),
        };
        if let Some(font) = self.fonts.get(&key) {
            return *font;
        }
        let wide: Vec<u16> = family.encode_utf16().chain([0]).collect();
        let font = unsafe {
            CreateFontW(
                -size_px.max(1),
                0,
                0,
                0,
                key.weight,
                if key.italic { 1 } else { 0 },
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                PCWSTR(wide.as_ptr()),
            )
        };
        self.fonts.insert(key, font);
        font
    }

    /// Convert RGBA to BGRA once per image id and keep it within the budget.
    fn cached_image(&mut self, id: ImageId, data: ImageData<'_>) -> Option<&CachedImage> {
        if !self.images.contains_key(&id.0) {
            let pixels = (data.width as usize) * (data.height as usize);
            if pixels == 0 || data.rgba.len() < pixels.saturating_mul(4) {
                return None;
            }
            let mut bgra = Vec::with_capacity(pixels * 4);
            for chunk in data.rgba[..pixels * 4].chunks_exact(4) {
                bgra.extend_from_slice(&[chunk[2], chunk[1], chunk[0], chunk[3]]);
            }
            let image = CachedImage {
                bgra,
                width: data.width as i32,
                height: data.height as i32,
            };
            self.image_bytes += image.bgra.len();
            self.images.insert(id.0, image);
            self.image_order.push_back(id.0);
            while self.image_bytes > IMAGE_CACHE_BUDGET {
                let Some(old) = self.image_order.pop_front() else {
                    break;
                };
                if let Some(old) = self.images.remove(&old) {
                    self.image_bytes = self.image_bytes.saturating_sub(old.bgra.len());
                }
            }
        }
        self.images.get(&id.0)
    }

    pub fn clear_image_cache(&mut self) {
        self.images.clear();
        self.image_order.clear();
        self.image_bytes = 0;
    }

    /// Drop cached fonts; call on DPI or theme font changes.
    pub fn clear_fonts(&mut self) {
        for (_, font) in self.fonts.drain() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
    }
}

impl Drop for GdiResources {
    fn drop(&mut self) {
        unsafe {
            for (_, brush) in self.brushes.drain() {
                let _ = DeleteObject(HGDIOBJ(brush.0));
            }
            for (_, font) in self.fonts.drain() {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontKey {
    size_px: i32,
    weight: i32,
    italic: bool,
    glyph: bool,
    family_hash: u64,
}

struct CachedImage {
    bgra: Vec<u8>,
    width: i32,
    height: i32,
}

fn hash_str(value: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// A persistent GDI back buffer. Only the dirty bounding box is blitted.
pub struct GdiDoubleBuffer {
    dc: Option<HDC>,
    bitmap: Option<HBITMAP>,
    old: Option<HGDIOBJ>,
    size: (i32, i32),
}

impl Default for GdiDoubleBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl GdiDoubleBuffer {
    pub fn new() -> Self {
        Self {
            dc: None,
            bitmap: None,
            old: None,
            size: (0, 0),
        }
    }

    /// Create or resize the back buffer to `width` x `height` physical pixels.
    pub fn ensure(&mut self, reference: HDC, width: i32, height: i32) {
        if self.dc.is_some() && self.size == (width, height) {
            return;
        }
        self.release();
        unsafe {
            let dc = CreateCompatibleDC(Some(reference));
            if dc.is_invalid() {
                return;
            }
            let bitmap = CreateCompatibleBitmap(reference, width, height);
            if bitmap.is_invalid() {
                let _ = DeleteDC(dc);
                return;
            }
            let old = SelectObject(dc, HGDIOBJ(bitmap.0));
            self.dc = Some(dc);
            self.bitmap = Some(bitmap);
            self.old = Some(old);
            self.size = (width, height);
        }
    }

    pub fn dc(&self) -> Option<HDC> {
        self.dc
    }

    pub fn release(&mut self) {
        unsafe {
            if let Some(dc) = self.dc.take() {
                if let Some(old) = self.old.take() {
                    let _ = SelectObject(dc, old);
                }
                let _ = DeleteDC(dc);
            }
            if let Some(bitmap) = self.bitmap.take() {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            self.size = (0, 0);
        }
    }

    /// Copy the dirty bounding box from the back buffer to the window DC.
    pub fn blit(&self, target: HDC, bounds: PxRect) {
        if bounds.is_empty() {
            return;
        }
        let Some(back) = self.dc else {
            return;
        };
        unsafe {
            let _ = BitBlt(
                target,
                bounds.left,
                bounds.top,
                bounds.width(),
                bounds.height(),
                Some(back),
                bounds.left,
                bounds.top,
                SRCCOPY,
            );
        }
    }
}

impl Drop for GdiDoubleBuffer {
    fn drop(&mut self) {
        self.release();
    }
}

/// A `Canvas` over one HDC (the back buffer during painting).
pub struct GdiCanvas<'a> {
    hdc: HDC,
    res: &'a mut GdiResources,
    scale: f32,
    dpi: f32,
    clip_depth: usize,
}

impl<'a> GdiCanvas<'a> {
    pub fn new(hdc: HDC, res: &'a mut GdiResources, scale: f32, dpi: f32) -> Self {
        unsafe {
            SetBkMode(hdc, TRANSPARENT);
        }
        Self {
            hdc,
            res,
            scale,
            dpi,
            clip_depth: 0,
        }
    }

    fn px(&self, rect: Rect) -> RECT {
        let px = rect.to_px(self.scale);
        RECT {
            left: px.left,
            top: px.top,
            right: px.right,
            bottom: px.bottom,
        }
    }
}

impl Canvas for GdiCanvas<'_> {
    fn scale(&self) -> f32 {
        self.scale
    }

    fn dpi(&self) -> f32 {
        self.dpi
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        if rect.is_empty() {
            return;
        }
        let brush = self.res.brush(color);
        let px = self.px(rect);
        unsafe {
            FillRect(self.hdc, &px, brush);
        }
    }

    fn text(&mut self, rect: Rect, text: &str, style: &TextStyle, align: TextAlign, color: Color) {
        if rect.width() <= 1.0 || text.is_empty() {
            return;
        }
        let family = family_name(&style.face);
        let size_px = (style.size * self.scale).round().max(1.0) as i32;
        let font = self.res.font(style, size_px, family);
        self.res.text_buf.clear();
        self.res.text_buf.extend(text.encode_utf16());
        let mut px = self.px(rect);
        unsafe {
            SelectObject(self.hdc, HGDIOBJ(font.0));
            SetTextColor(self.hdc, COLORREF(color.to_colorref()));
            let base = DT_SINGLELINE.0 | DT_VCENTER.0 | DT_NOPREFIX.0 | DT_END_ELLIPSIS.0;
            let align = match align {
                TextAlign::Left => DT_LEFT.0,
                TextAlign::Center => DT_CENTER.0,
                TextAlign::Right => DT_RIGHT.0,
            };
            // `text_buf` and `px` are disjoint fields of different owners.
            let mut wide = std::mem::take(&mut self.res.text_buf);
            DrawTextW(self.hdc, &mut wide, &mut px, DRAW_TEXT_FORMAT(base | align));
            self.res.text_buf = wide;
        }
    }

    fn measure_text(&mut self, text: &str, style: &TextStyle) -> Size {
        if text.is_empty() {
            return Size::ZERO;
        }
        let family = family_name(&style.face);
        let size_px = (style.size * self.scale).round().max(1.0) as i32;
        let font = self.res.font(style, size_px, family);
        self.res.text_buf.clear();
        self.res.text_buf.extend(text.encode_utf16());
        let mut px = RECT::default();
        unsafe {
            SelectObject(self.hdc, HGDIOBJ(font.0));
            let mut wide = std::mem::take(&mut self.res.text_buf);
            DrawTextW(
                self.hdc,
                &mut wide,
                &mut px,
                DRAW_TEXT_FORMAT(DT_CALCRECT.0 | DT_SINGLELINE.0 | DT_NOPREFIX.0),
            );
            self.res.text_buf = wide;
        }
        Size::new(
            (px.right - px.left) as f32 / self.scale,
            (px.bottom - px.top) as f32 / self.scale,
        )
    }

    fn ellipse(&mut self, rect: Rect, color: Color) {
        if rect.width() <= 1.0 || rect.height() <= 1.0 {
            return;
        }
        let brush = self.res.brush(color);
        let px = self.px(rect);
        unsafe {
            let old_brush = SelectObject(self.hdc, HGDIOBJ(brush.0));
            let old_pen = SelectObject(self.hdc, GetStockObject(NULL_PEN));
            let _ = Ellipse(self.hdc, px.left, px.top, px.right, px.bottom);
            let _ = SelectObject(self.hdc, old_pen);
            let _ = SelectObject(self.hdc, old_brush);
        }
    }

    fn vertical_gradient(&mut self, rect: Rect, top: Color, bottom: Color) {
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let px = rect.to_px(self.scale);
        let vertex = |color: Color, x: i32, y: i32| TRIVERTEX {
            x,
            y,
            Red: (color.r as u16) << 8,
            Green: (color.g as u16) << 8,
            Blue: (color.b as u16) << 8,
            Alpha: 0xff00,
        };
        let mut vertices = [
            vertex(top, px.left, px.top),
            vertex(bottom, px.right, px.bottom),
        ];
        let gradient = [GRADIENT_RECT {
            UpperLeft: 0,
            LowerRight: 1,
        }];
        unsafe {
            let _ = GradientFill(
                self.hdc,
                &mut vertices,
                gradient.as_ptr() as *const c_void,
                1,
                GRADIENT_FILL_RECT_V,
            );
        }
    }

    fn image(&mut self, rect: Rect, crop_square: bool, id: ImageId, data: ImageData<'_>) {
        if rect.is_empty() {
            return;
        }
        let Some(pixels) = self.res.cached_image(id, data) else {
            return;
        };
        let side = pixels.width.min(pixels.height).max(1);
        let (src_x, src_y, src_w, src_h) = if crop_square {
            (
                (pixels.width - side) / 2,
                (pixels.height - side) / 2,
                side,
                side,
            )
        } else {
            (0, 0, pixels.width, pixels.height)
        };
        let px = rect.to_px(self.scale);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: pixels.width,
                // Top-down DIB: rows arrive in image order.
                biHeight: -pixels.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let saved = SaveDC(self.hdc);
            SetStretchBltMode(self.hdc, HALFTONE);
            let _ = StretchDIBits(
                self.hdc,
                px.left,
                px.top,
                px.right - px.left,
                px.bottom - px.top,
                src_x,
                src_y,
                src_w,
                src_h,
                Some(pixels.bgra.as_ptr() as *const c_void),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            let _ = RestoreDC(self.hdc, saved);
        }
    }

    fn push_clip(&mut self, rect: Rect) {
        let px = rect.to_px(self.scale);
        unsafe {
            let saved = SaveDC(self.hdc);
            self.clip_depth += 1;
            let _ = IntersectClipRect(self.hdc, px.left, px.top, px.right, px.bottom);
            // The saved DC value is stashed in the GDI resource stack implicitly:
            // RestoreDC is called with -1 in `pop_clip`.
            let _ = saved;
        }
    }

    fn pop_clip(&mut self) {
        if self.clip_depth > 0 {
            self.clip_depth -= 1;
            unsafe {
                let _ = RestoreDC(self.hdc, -1);
            }
        }
    }
}

impl Drop for GdiCanvas<'_> {
    fn drop(&mut self) {
        unsafe {
            while self.clip_depth > 0 {
                self.clip_depth -= 1;
                let _ = RestoreDC(self.hdc, -1);
            }
        }
    }
}

/// Resolve the typeface for a style. `Ui` means "the theme family", which the
/// painter encodes as `Named`; when it does not, Microsoft YaHei UI is used.
fn family_name(face: &FontFace) -> &str {
    match face {
        FontFace::Ui => "Microsoft YaHei UI",
        FontFace::Glyph => "Segoe MDL2 Assets",
        FontFace::Named(name) => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_cache_respects_the_budget() {
        let mut res = GdiResources::new();
        // 1024 x 1024 RGBA = 4 MB per image; five images exceed 16 MB.
        let pixels = vec![0u8; 1024 * 1024 * 4];
        for id in 0..5u64 {
            let data = ImageData {
                rgba: &pixels,
                width: 1024,
                height: 1024,
            };
            assert!(res.cached_image(ImageId(id), data).is_some());
        }
        assert!(res.image_bytes <= IMAGE_CACHE_BUDGET);
        assert!(res.images.len() < 5);
    }

    #[test]
    fn image_cache_reuses_the_same_id() {
        let mut res = GdiResources::new();
        let pixels = vec![0u8; 4 * 4 * 4];
        let data = ImageData {
            rgba: &pixels,
            width: 4,
            height: 4,
        };
        assert!(res.cached_image(ImageId(7), data).is_some());
        let before = res.image_bytes;
        assert!(res.cached_image(ImageId(7), data).is_some());
        assert_eq!(res.image_bytes, before);
    }
}
