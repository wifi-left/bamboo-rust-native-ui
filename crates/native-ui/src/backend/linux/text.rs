// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! cosmic-text integration for the Linux software canvas.
//!
//! One [`FontSystem`] and one [`SwashCache`] live for the window; every text
//! draw shapes a small buffer and paints glyph pixels through a callback, so
//! the canvas owns the blending and clipping.

use cosmic_text::{
    Align, Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Shaping,
    SwashCache, Weight, Wrap,
};

use crate::backend::{FontFace, TextAlign, TextStyle, TextOverflow};
use crate::color::Color;
use crate::geometry::{PxRect, Size};

/// Create the per-window text state. Loading system fonts is the expensive
/// part; it happens once.
pub(crate) fn resources() -> (FontSystem, SwashCache) {
    (FontSystem::new(), SwashCache::new())
}

fn attrs(style: &TextStyle) -> Attrs<'_> {
    let family = match &style.face {
        FontFace::Ui => Family::SansSerif,
        FontFace::Glyph => Family::Name("Noto Sans Symbols 2"),
        FontFace::Named(name) => Family::Name(name),
    };
    let weight = Weight(style.weight.to_windows() as u16);
    Attrs::new()
        .family(family)
        .weight(weight)
        .style(if style.italic {
            cosmic_text::Style::Italic
        } else {
            cosmic_text::Style::Normal
        })
}

fn metrics(style: &TextStyle, scale: f32) -> Metrics {
    let size = (style.size * scale).max(1.0);
    Metrics::new(size, size * 1.25)
}

/// Measured size of one line, in DIPs.
pub(crate) fn measure(
    font_system: &mut FontSystem,
    text: &str,
    style: &TextStyle,
    scale: f32,
) -> Size {
    let metrics = metrics(style, scale);
    let mut buffer = Buffer::new(font_system, metrics);
    buffer.set_size(None, None);
    buffer.set_wrap(Wrap::None);
    let attrs = attrs(style);
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(font_system, false);
    let mut width: f32 = 0.0;
    let mut height: f32 = 0.0;
    for run in buffer.layout_runs() {
        width = width.max(run.line_w);
        height = height.max(run.line_top + run.line_height);
    }
    Size::new(width / scale, height / scale)
}

/// Draw one line into `rect` (physical pixels). `put` receives absolute pixel
/// coordinates and an RGBA color with the glyph's coverage in alpha.
pub(crate) fn draw(
    font_system: &mut FontSystem,
    swash: &mut SwashCache,
    text: &str,
    style: &TextStyle,
    rect: PxRect,
    align: TextAlign,
    color: Color,
    scale: f32,
    overflow: TextOverflow,
    mut put: impl FnMut(i32, i32, [u8; 4]),
) {
    if text.is_empty() || rect.is_empty() {
        return;
    }
    let metrics = metrics(style, scale);
    let line_height = metrics.line_height;
    let mut buffer = Buffer::new(font_system, metrics);
    buffer.set_size(Some(rect.width() as f32), Some(rect.height() as f32));
    buffer.set_wrap(Wrap::None);
    buffer.set_ellipsize(match overflow {
        TextOverflow::Ellipsis => {
            Ellipsize::End(EllipsizeHeightLimit::Height(rect.height() as f32))
        }
        TextOverflow::Clip => Ellipsize::None,
    });
    let attrs = attrs(style);
    let alignment = match align {
        TextAlign::Left => Some(Align::Left),
        TextAlign::Center => Some(Align::Center),
        TextAlign::Right => Some(Align::Right),
    };
    buffer.set_text(text, &attrs, Shaping::Advanced, alignment);
    buffer.shape_until_scroll(font_system, false);
    let y_offset = ((rect.height() as f32 - line_height) * 0.5).max(0.0);
    let origin_x = rect.left;
    let origin_y = rect.top + y_offset as i32;
    let base = cosmic_text::Color::rgba(color.r, color.g, color.b, 255);
    buffer.draw(font_system, swash, base, |x, y, w, h, pixel| {
        let rgba = pixel.as_rgba();
        for dy in 0..h as i32 {
            for dx in 0..w as i32 {
                put(origin_x + x + dx, origin_y + y + dy, rgba);
            }
        }
    });
}
