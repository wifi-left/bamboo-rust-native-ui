// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Portable software canvas for Linux/X11.
//!
//! The window owns one BGRA buffer, one [`FontSystem`] and one [`SwashCache`].
//! Each paint creates a short-lived [`SoftwareCanvas`] over the buffer; the
//! X11 presenter copies the dirty rectangles to the server (MIT-SHM when
//! available).

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use cosmic_text::{FontSystem, SwashCache};

use crate::backend::common::coverage::{shape_coverage, CoverageShape};
use crate::backend::{Canvas, ImageData, ImageId, TextAlign, TextStyle, TextOverflow};
use crate::color::Color;
use crate::geometry::{Corners, PxRect, Rect, Size};

/// Supersampling per axis for anti-aliased shapes.
const SAMPLES: usize = 4;
/// Geometry maps kept in the per-window cache.
const MAX_COVERAGE: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CoverageKey {
    width: usize,
    height: usize,
    shape: CoverageShape,
}

struct CachedImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// Per-window caches: fonts, coverage maps and decoded images.
pub(crate) struct SoftwareResources {
    pub(crate) font_system: FontSystem,
    pub(crate) swash: SwashCache,
    coverage: HashMap<CoverageKey, Rc<Vec<u8>>>,
    coverage_order: VecDeque<CoverageKey>,
    images: HashMap<u64, CachedImage>,
}

impl SoftwareResources {
    pub(crate) fn new() -> Self {
        let (font_system, swash) = super::text::resources();
        Self {
            font_system,
            swash,
            coverage: HashMap::new(),
            coverage_order: VecDeque::new(),
            images: HashMap::new(),
        }
    }

    fn coverage(
        &mut self,
        width: usize,
        height: usize,
        shape: CoverageShape,
    ) -> Rc<Vec<u8>> {
        let key = CoverageKey {
            width,
            height,
            shape,
        };
        if let Some(map) = self.coverage.get(&key) {
            return map.clone();
        }
        let map = Rc::new(shape_coverage(width, height, shape, SAMPLES));
        self.coverage.insert(key, map.clone());
        self.coverage_order.push_back(key);
        while self.coverage_order.len() > MAX_COVERAGE {
            if let Some(old) = self.coverage_order.pop_front() {
                self.coverage.remove(&old);
            }
        }
        map
    }

    fn image(&mut self, id: ImageId, data: ImageData<'_>) -> &CachedImage {
        self.images.entry(id.0).or_insert_with(|| CachedImage {
            width: data.width,
            height: data.height,
            pixels: data.rgba.to_vec(),
        })
    }
}

/// A `Canvas` over the window's BGRA buffer.
pub(crate) struct SoftwareCanvas<'a> {
    pixels: &'a mut [u8],
    width: usize,
    height: usize,
    scale: f32,
    dpi: f32,
    resources: &'a mut SoftwareResources,
    clip: Vec<PxRect>,
    base_clip: PxRect,
    full: PxRect,
}

impl<'a> SoftwareCanvas<'a> {
    pub(crate) fn new(
        pixels: &'a mut [u8],
        width: usize,
        height: usize,
        scale: f32,
        dpi: f32,
        resources: &'a mut SoftwareResources,
    ) -> Self {
        let full = PxRect {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        Self {
            pixels,
            width,
            height,
            scale,
            dpi,
            resources,
            clip: Vec::new(),
            base_clip: full,
            full,
        }
    }

    /// The host owns the outer damage clip. Widgets can only pop their own
    /// nested clips, and a plain frame needs no clip-stack allocation.
    #[cfg(feature = "wayland")]
    pub(crate) fn set_damage_clip(&mut self, rect: Rect) {
        self.base_clip = self.px(rect);
    }

    fn clip_now(&self) -> PxRect {
        self.clip.last().copied().unwrap_or(self.base_clip)
    }

    fn px(&self, rect: Rect) -> PxRect {
        rect.to_px(self.scale).intersect(self.full).unwrap_or_default()
    }

    fn paint_mask(&mut self, rect: Rect, shape: CoverageShape, color: Color) {
        let px = self.px(rect);
        if px.is_empty() {
            return;
        }
        let clip = self.clip_now();
        let Some(area) = px.intersect(clip) else { return };
        let width = px.width() as usize;
        let height = px.height() as usize;
        let coverage = self.resources.coverage(width, height, shape);
        for y in (area.top - px.top) as usize..(area.bottom - px.top) as usize {
            for x in (area.left - px.left) as usize..(area.right - px.left) as usize {
                let alpha = coverage[y * width + x];
                if alpha == 0 {
                    continue;
                }
                blend(
                    self.pixels,
                    self.width,
                    self.height,
                    clip,
                    px.left + x as i32,
                    px.top + y as i32,
                    color,
                    alpha,
                );
            }
        }
    }

    fn fill_px(&mut self, px: PxRect, color: Color, alpha: u8) {
        let clip = self.clip_now();
        let Some(area) = px.intersect(clip) else {
            return;
        };
        if alpha == 0 {
            return;
        }
        if alpha == 255 {
            let bgra = [color.b, color.g, color.r, 255];
            let row_bytes = area.width() as usize * 4;
            for y in area.top..area.bottom {
                let start = (y as usize * self.width + area.left as usize) * 4;
                for pixel in self.pixels[start..start + row_bytes].chunks_exact_mut(4) {
                    pixel.copy_from_slice(&bgra);
                }
            }
            return;
        }
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                blend(
                    self.pixels,
                    self.width,
                    self.height,
                    clip,
                    x,
                    y,
                    color,
                    alpha,
                );
            }
        }
    }

    fn image_masked(
        &mut self,
        rect: Rect,
        radius: Option<f32>,
        circle: bool,
        crop_square: bool,
        id: ImageId,
        data: ImageData<'_>,
    ) {
        let px = self.px(rect);
        if px.is_empty() {
            return;
        }
        let mask = if circle {
            Some(self.resources.coverage(
                px.width() as usize,
                px.height() as usize,
                CoverageShape::Circle,
            ))
        } else if let Some(radius) = radius {
            let radius = (radius * self.scale).round() as i32;
            Some(self.resources.coverage(
                px.width() as usize,
                px.height() as usize,
                CoverageShape::Corners([radius; 4]),
            ))
        } else {
            None
        };
        let clip = self.clip_now();
        let cached = self.resources.image(id, data);
        let (src_left, src_top, src_w, src_h) = if crop_square {
            let side = cached.width.min(cached.height) as f32;
            (
                (cached.width as f32 - side) * 0.5,
                (cached.height as f32 - side) * 0.5,
                side,
                side,
            )
        } else {
            (0.0, 0.0, cached.width as f32, cached.height as f32)
        };
        if src_w <= 0.0 || src_h <= 0.0 {
            return;
        }
        if cached.width == 0 || cached.height == 0 {
            return;
        }
        let dw = px.width() as f32;
        let dh = px.height() as f32;
        let sw = cached.width as f32;
        let sh = cached.height as f32;
        for y in 0..px.height() {
            for x in 0..px.width() {
                let alpha = mask
                    .as_ref()
                    .map(|mask| mask[y as usize * px.width() as usize + x as usize])
                    .unwrap_or(255);
                if alpha == 0 {
                    continue;
                }
                let sx = src_left + (x as f32 + 0.5) / dw * src_w;
                let sy = src_top + (y as f32 + 0.5) / dh * src_h;
                let [r, g, b, a] = sample(cached, sx, sy, sw, sh);
                if a == 0 {
                    continue;
                }
                let coverage = (alpha as u32 * a as u32 / 255) as u8;
                blend(
                    self.pixels,
                    self.width,
                    self.height,
                    clip,
                    px.left + x,
                    px.top + y,
                    Color::new(r, g, b),
                    coverage,
                );
            }
        }
    }
}

impl Canvas for SoftwareCanvas<'_> {
    fn scale(&self) -> f32 {
        self.scale
    }

    fn dpi(&self) -> f32 {
        self.dpi
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let px = self.px(rect);
        self.fill_px(px, color, 255);
    }

    fn fill_translucent(&mut self, rect: Rect, color: Color, alpha: f32) {
        let alpha = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        let px = self.px(rect);
        self.fill_px(px, color, alpha);
    }

    fn ellipse(&mut self, rect: Rect, color: Color) {
        self.paint_mask(rect, CoverageShape::Ellipse, color);
    }

    fn vertical_gradient(&mut self, rect: Rect, top: Color, bottom: Color) {
        let px = self.px(rect);
        let clip = self.clip_now();
        let Some(area) = px.intersect(clip) else {
            return;
        };
        let height = px.height().max(1) as f32;
        for y in area.top..area.bottom {
            let t = ((y - px.top) as f32 / height).clamp(0.0, 1.0);
            let color = mix(top, bottom, t);
            for x in area.left..area.right {
                blend(
                    self.pixels,
                    self.width,
                    self.height,
                    clip,
                    x,
                    y,
                    color,
                    255,
                );
            }
        }
    }

    fn vertical_gradient_round(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
        let px = self.px(rect);
        if px.is_empty() {
            return;
        }
        let radius = (radius * self.scale).round() as i32;
        let coverage = self.resources.coverage(
            px.width() as usize,
            px.height() as usize,
            CoverageShape::Corners([radius; 4]),
        );
        let clip = self.clip_now();
        let height = px.height().max(1) as f32;
        for y in 0..px.height() {
            let t = (y as f32 / height).clamp(0.0, 1.0);
            let color = mix(top, bottom, t);
            for x in 0..px.width() {
                let alpha = coverage[y as usize * px.width() as usize + x as usize];
                if alpha == 0 {
                    continue;
                }
                blend(
                    self.pixels,
                    self.width,
                    self.height,
                    clip,
                    px.left + x,
                    px.top + y,
                    color,
                    alpha,
                );
            }
        }
    }

    fn fill_round_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        let radius = (radius * self.scale).round() as i32;
        self.paint_mask(rect, CoverageShape::Corners([radius; 4]), color);
    }

    fn fill_round_rect_corners(&mut self, rect: Rect, corners: Corners, color: Color) {
        let shape = corner_shape(corners, self.scale);
        self.paint_mask(rect, CoverageShape::Corners(shape), color);
    }

    fn stroke_round_rect(&mut self, rect: Rect, radius: f32, thickness: f32, color: Color) {
        let radius = (radius * self.scale).round() as i32;
        let thickness = (thickness * self.scale).round() as i32;
        self.paint_mask(
            rect,
            CoverageShape::Ring { radius, thickness },
            color,
        );
    }

    fn stroke_round_rect_corners(
        &mut self,
        rect: Rect,
        corners: Corners,
        thickness: f32,
        color: Color,
    ) {
        let shape = corner_shape(corners, self.scale);
        let thickness = (thickness * self.scale).round() as i32;
        self.paint_mask(
            rect,
            CoverageShape::RingCorners {
                corners: shape,
                thickness,
            },
            color,
        );
    }

    fn fill_round_frame(
        &mut self,
        rect: Rect,
        corners: Corners,
        thickness: f32,
        border: Color,
        fill: Color,
    ) {
        let px = self.px(rect);
        if px.is_empty() {
            return;
        }
        let thickness_px = (thickness * self.scale).round() as i32;
        let corners = corner_shape(corners, self.scale);
        let outer = self.resources.coverage(
            px.width() as usize,
            px.height() as usize,
            CoverageShape::Corners(corners),
        );
        let inner_w = (px.width() - thickness_px * 2).max(0) as usize;
        let inner_h = (px.height() - thickness_px * 2).max(0) as usize;
        let inner_corners = corners.map(|r| (r - thickness_px).max(0));
        let inner = if inner_w > 0 && inner_h > 0 {
            Some(self.resources.coverage(
                inner_w,
                inner_h,
                CoverageShape::Corners(inner_corners),
            ))
        } else {
            None
        };
        let clip = self.clip_now();
        for y in 0..px.height() {
            for x in 0..px.width() {
                let alpha = outer[y as usize * px.width() as usize + x as usize];
                if alpha == 0 {
                    continue;
                }
                let ix = x - thickness_px;
                let iy = y - thickness_px;
                let inner_alpha = inner
                    .as_ref()
                    .filter(|_| ix >= 0 && iy >= 0 && (ix as usize) < inner_w && (iy as usize) < inner_h)
                    .map(|inner| inner[iy as usize * inner_w + ix as usize])
                    .unwrap_or(0);
                let color = mix(border, fill, inner_alpha as f32 / 255.0);
                blend(
                    self.pixels,
                    self.width,
                    self.height,
                    clip,
                    px.left + x,
                    px.top + y,
                    color,
                    alpha,
                );
            }
        }
    }

    fn fill_circle(&mut self, rect: Rect, color: Color) {
        self.paint_mask(rect, CoverageShape::Circle, color);
    }

    fn text(
        &mut self,
        rect: Rect,
        text: &str,
        style: &TextStyle,
        align: TextAlign,
        color: Color,
    ) {
        self.text_overflow(rect, text, style, align, color, TextOverflow::Ellipsis);
    }

    fn text_overflow(
        &mut self,
        rect: Rect,
        text: &str,
        style: &TextStyle,
        align: TextAlign,
        color: Color,
        overflow: TextOverflow,
    ) {
        let px = self.px(rect);
        if px.is_empty() || text.is_empty() {
            return;
        }
        let clip = self.clip_now();
        if px.intersect(clip).is_none() {
            return;
        }
        let width = self.width;
        let height = self.height;
        let scale = self.scale;
        let resources = &mut *self.resources;
        let pixels = &mut *self.pixels;
        super::text::draw(
            &mut resources.font_system,
            &mut resources.swash,
            text,
            style,
            px,
            align,
            color,
            scale,
            overflow,
            |x, y, rgba| {
                blend_rgba(pixels, width, height, clip, x, y, rgba);
            },
        );
    }

    fn measure_text(&mut self, text: &str, style: &TextStyle) -> Size {
        super::text::measure(&mut self.resources.font_system, text, style, self.scale)
    }

    fn image(&mut self, rect: Rect, crop_square: bool, id: ImageId, data: ImageData<'_>) {
        self.image_masked(rect, None, false, crop_square, id, data);
    }

    fn image_circle(&mut self, rect: Rect, crop_square: bool, id: ImageId, data: ImageData<'_>) {
        self.image_masked(rect, None, true, crop_square, id, data);
    }

    fn image_round(
        &mut self,
        rect: Rect,
        radius: f32,
        crop_square: bool,
        id: ImageId,
        data: ImageData<'_>,
    ) {
        self.image_masked(rect, Some(radius), false, crop_square, id, data);
    }

    fn push_clip(&mut self, rect: Rect) {
        let px = self.px(rect);
        let clip = self.clip_now();
        let next = px.intersect(clip).unwrap_or_default();
        self.clip.push(next);
    }

    fn pop_clip(&mut self) {
        self.clip.pop();
    }
}

fn corner_shape(corners: Corners, scale: f32) -> [i32; 4] {
    [
        (corners.top_left * scale).round() as i32,
        (corners.top_right * scale).round() as i32,
        (corners.bottom_right * scale).round() as i32,
        (corners.bottom_left * scale).round() as i32,
    ]
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color::new(lerp(a.r, b.r), lerp(a.g, b.g), lerp(a.b, b.b))
}

fn blend(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    clip: PxRect,
    x: i32,
    y: i32,
    color: Color,
    alpha: u8,
) {
    if x < clip.left || y < clip.top || x >= clip.right || y >= clip.bottom || alpha == 0 {
        return;
    }
    if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
        return;
    }
    let index = (y as usize * width + x as usize) * 4;
    if alpha == 255 {
        pixels[index] = color.b;
        pixels[index + 1] = color.g;
        pixels[index + 2] = color.r;
        pixels[index + 3] = 255;
        return;
    }
    let a = alpha as u32;
    let inv = 255 - a;
    pixels[index] = ((color.b as u32 * a + pixels[index] as u32 * inv) / 255) as u8;
    pixels[index + 1] = ((color.g as u32 * a + pixels[index + 1] as u32 * inv) / 255) as u8;
    pixels[index + 2] = ((color.r as u32 * a + pixels[index + 2] as u32 * inv) / 255) as u8;
    pixels[index + 3] = 255;
}

fn blend_rgba(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    clip: PxRect,
    x: i32,
    y: i32,
    rgba: [u8; 4],
) {
    let [r, g, b, a] = rgba;
    if a == 0 {
        return;
    }
    blend(pixels, width, height, clip, x, y, Color::new(r, g, b), a);
}

fn sample(image: &CachedImage, x: f32, y: f32, width: f32, height: f32) -> [u8; 4] {
    let x = x.clamp(0.0, (width - 1.0).max(0.0));
    let y = y.clamp(0.0, (height - 1.0).max(0.0));
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(image.width.saturating_sub(1));
    let y1 = (y0 + 1).min(image.height.saturating_sub(1));
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let at = |x: u32, y: u32| -> [u8; 4] {
        let index = ((y * image.width + x) * 4) as usize;
        [
            image.pixels[index],
            image.pixels[index + 1],
            image.pixels[index + 2],
            image.pixels[index + 3],
        ]
    };
    let p00 = at(x0, y0);
    let p10 = at(x1, y0);
    let p01 = at(x0, y1);
    let p11 = at(x1, y1);
    let lerp = |a: u8, b: u8, t: f32| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    let mut out = [0u8; 4];
    for channel in 0..4 {
        let top = lerp(p00[channel], p10[channel], fx);
        let bottom = lerp(p01[channel], p11[channel], fx);
        out[channel] = lerp(top, bottom, fy);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::TextStyle;

    #[cfg(feature = "wayland")]
    #[test]
    fn damage_clip_survives_nested_widget_clips() {
        let mut resources = SoftwareResources::new();
        let mut pixels = [0; 8 * 8 * 4];
        let mut canvas = SoftwareCanvas::new(&mut pixels, 8, 8, 1.0, 96.0, &mut resources);
        let full = Rect::new(0.0, 0.0, 8.0, 8.0);
        canvas.set_damage_clip(Rect::new(2.0, 2.0, 4.0, 4.0));
        canvas.push_clip(full);
        canvas.pop_clip();
        canvas.pop_clip();
        canvas.fill_rect(full, Color::new(10, 20, 30));
        canvas.fill_circle(full, Color::new(20, 30, 40));
        assert_eq!(pixels.chunks_exact(4).filter(|p| p[3] != 0).count(), 4);
    }

    #[test]
    fn fills_rounds_circles_and_text_into_bgra() {
        let mut resources = SoftwareResources::new();
        let mut buffer = vec![0u8; 160 * 80 * 4];
        {
            let mut canvas =
                SoftwareCanvas::new(&mut buffer, 160, 80, 1.0, 96.0, &mut resources);
            canvas.fill_rect(Rect::new(0.0, 0.0, 160.0, 80.0), Color::new(10, 20, 30));
            canvas.fill_round_rect(
                Rect::new(8.0, 8.0, 72.0, 56.0),
                6.0,
                Color::new(200, 50, 50),
            );
            canvas.fill_circle(Rect::new(88.0, 8.0, 136.0, 56.0), Color::new(50, 200, 50));
            canvas.text(
                Rect::from_xywh(8.0, 56.0, 142.0, 22.0),
                "Hello 中文",
                &TextStyle::ui(13.0),
                TextAlign::Left,
                Color::new(255, 255, 255),
            );
        }
        let pixel = |x: usize, y: usize| {
            let index = (y * 160 + x) * 4;
            [buffer[index], buffer[index + 1], buffer[index + 2]]
        };
        assert_eq!(pixel(0, 0), [30, 20, 10]);
        assert_eq!(pixel(24, 24), [50, 50, 200]);
        assert_eq!(pixel(112, 32), [50, 200, 50]);
        let mut ink = 0;
        for y in 56..78 {
            for x in 8..150 {
                if pixel(x, y) != [30, 20, 10] {
                    ink += 1;
                }
            }
        }
        assert!(ink > 0, "text should paint pixels");
    }
}
