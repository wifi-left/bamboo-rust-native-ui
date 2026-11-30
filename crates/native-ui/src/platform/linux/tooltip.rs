// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Self-painted X11 tooltips.
//!
//! A tooltip is a small override-redirect window painted with the theme's
//! small font, mapped next to the pointer or below the widget it describes. It
//! takes no input: moving onto it makes the owner lose the pointer and the
//! `Ui` reports a new target, which dismisses the tip — the X11 equivalent of
//! the click-through Windows `WS_EX_TRANSPARENT` popup.
//!
//! The host owns the dwell (450 ms) and the auto-hide (5 s); this module only
//! measures, places, paints and destroys one tip window.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Gcontext, ImageFormat, PropMode,
    Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::backend::linux::software::{SoftwareCanvas, SoftwareResources};
use crate::backend::{Canvas, TextAlign};
use crate::geometry::{Rect, Size};
use crate::painter::Painter;
use crate::ui::TooltipAnchor;

pub(crate) const DWELL_MS: u64 = 450;
pub(crate) const HIDE_AFTER_MS: u64 = 5_000;

const PAD_X: f32 = 8.0;
const PAD_Y: f32 = 5.0;
/// Gap between a widget's bottom (or a pointer) and the tip.
const GAP: f32 = 8.0;
const POINTER_GAP: (f32, f32) = (8.0, 14.0);
const EDGE: f32 = 4.0;
const MAX_WIDTH: f32 = 360.0;

/// A mapped tooltip window.
pub(crate) struct TipWindow {
    pub(crate) window: Window,
}

/// Split into lines and ellipsize each to `max_width` DIPs; returns the text
/// size (DIPs) inside the padding.
fn layout_text(
    text: &str,
    max_width: f32,
    canvas: &mut SoftwareCanvas<'_>,
    painter: &Painter,
) -> (Size, Vec<String>) {
    let style = painter.small();
    let line_height = canvas.measure_text("Ag", style).height;
    let mut lines = Vec::new();
    let mut width = 0.0f32;
    for raw in text.split('\n') {
        let raw = raw.trim_end_matches('\r');
        if canvas.measure_text(raw, style).width <= max_width {
            width = width.max(canvas.measure_text(raw, style).width);
            lines.push(raw.to_string());
            continue;
        }
        // Trim characters until the ellipsis fits.
        let mut fitted = raw.to_string();
        let ellipsis = '…';
        while !fitted.is_empty() {
            let candidate = format!("{fitted}{ellipsis}");
            if canvas.measure_text(&candidate, style).width <= max_width {
                width = width.max(canvas.measure_text(&candidate, style).width);
                lines.push(candidate);
                break;
            }
            fitted.pop();
        }
        if fitted.is_empty() {
            lines.push(ellipsis.to_string());
        }
    }
    let height = lines.len().max(1) as f32 * line_height;
    (Size::new(width, height), lines)
}

/// `(x, y)` in pixels that keeps `size` inside the screen, flipping the
/// primary placement first.
fn clamp(x: i32, y: i32, size: (i32, i32), screen: (i32, i32), scale: f32) -> (i32, i32) {
    let edge = (EDGE * scale).round() as i32;
    let x = x
        .min(screen.0 - size.0 - edge)
        .max(edge);
    let y = y
        .min(screen.1 - size.1 - edge)
        .max(edge);
    (x, y)
}

/// The popup's top-left for a pointer anchor (screen pixels).
pub(crate) fn place_pointer(
    point: (i32, i32),
    size: (i32, i32),
    screen: (i32, i32),
    scale: f32,
) -> (i32, i32) {
    let gap_x = (POINTER_GAP.0 * scale).round() as i32;
    let gap_y = (POINTER_GAP.1 * scale).round() as i32;
    let mut x = point.0 + gap_x;
    let mut y = point.1 + gap_y;
    if x + size.0 > screen.0 {
        x = point.0 - size.0 - gap_x;
    }
    if y + size.1 > screen.1 {
        y = point.1 - size.1 - gap_y;
    }
    clamp(x, y, size, screen, scale)
}

/// The popup's top-left for a widget anchor (`[left, top, right, bottom]` in
/// screen pixels): below the widget, flipped above when it would not fit.
pub(crate) fn place_widget(
    rect: [i32; 4],
    size: (i32, i32),
    screen: (i32, i32),
    scale: f32,
) -> (i32, i32) {
    let gap = (GAP * scale).round() as i32;
    let x = rect[0];
    let below = rect[3] + gap;
    let y = if below + size.1 > screen.1 - (EDGE * scale).round() as i32 {
        rect[1] - size.1 - gap
    } else {
        below
    };
    clamp(x, y, size, screen, scale)
}

/// Measure, place, paint and map one tooltip. `origin` is the owner's client
/// origin on the root; `owner` its client size in DIPs; `screen` the screen
/// size in pixels.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    conn: &RustConnection,
    root: Window,
    depth: u8,
    visual: u32,
    gc: Gcontext,
    resources: &mut SoftwareResources,
    painter: &Painter,
    scale: f32,
    dpi: f32,
    text: &str,
    anchor: TooltipAnchor,
    origin: (i32, i32),
    owner: Rect,
    screen: (i32, i32),
) -> Option<TipWindow> {
    let max_width = (owner.width() - EDGE * 2.0)
        .min(MAX_WIDTH)
        .max(40.0);
    let (text_size, lines) = {
        let mut scratch = [0u8; 4];
        let mut canvas = SoftwareCanvas::new(&mut scratch, 1, 1, scale, dpi, resources);
        layout_text(text, max_width, &mut canvas, painter)
    };
    let size = Size::new(
        (text_size.width + PAD_X * 2.0).min(max_width).max(40.0),
        text_size.height + PAD_Y * 2.0,
    );
    let px_w = (size.width * scale).ceil().clamp(1.0, u16::MAX as f32) as u16;
    let px_h = (size.height * scale).ceil().clamp(1.0, u16::MAX as f32) as u16;
    let (x, y) = match anchor {
        TooltipAnchor::Pointer(point) => place_pointer(
            (
                origin.0 + (point.x * scale).round() as i32,
                origin.1 + (point.y * scale).round() as i32,
            ),
            (px_w as i32, px_h as i32),
            screen,
            scale,
        ),
        TooltipAnchor::Widget(rect) => place_widget(
            [
                origin.0 + (rect.left * scale).round() as i32,
                origin.1 + (rect.top * scale).round() as i32,
                origin.0 + (rect.right * scale).round() as i32,
                origin.1 + (rect.bottom * scale).round() as i32,
            ],
            (px_w as i32, px_h as i32),
            screen,
            scale,
        ),
    };

    let window = conn.generate_id().ok()?;
    let background = painter.palette().card;
    let pixel = (background.r as u32) << 16 | (background.g as u32) << 8 | background.b as u32;
    conn.create_window(
        depth,
        window,
        root,
        x.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        y.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        px_w,
        px_h,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &CreateWindowAux {
            override_redirect: Some(1),
            event_mask: Some(EventMask::EXPOSURE),
            background_pixel: Some(pixel),
            border_pixel: Some(pixel),
            save_under: Some(1),
            ..Default::default()
        },
    )
    .ok()?;
    if let (Ok(window_type), Ok(tooltip_type)) = (
        super::intern(conn, b"_NET_WM_WINDOW_TYPE"),
        super::intern(conn, b"_NET_WM_WINDOW_TYPE_TOOLTIP"),
    ) {
        let _ = conn.change_property32(
            PropMode::REPLACE,
            window,
            window_type,
            AtomEnum::ATOM,
            &[tooltip_type],
        );
    }

    let mut buffer = vec![0u8; px_w as usize * px_h as usize * 4];
    {
        let palette = *painter.palette();
        let mut canvas = SoftwareCanvas::new(
            &mut buffer,
            px_w as usize,
            px_h as usize,
            scale,
            dpi,
            resources,
        );
        let full = Rect::from_xywh(0.0, 0.0, size.width, size.height);
        painter.round_rect(&mut canvas, full, 4.0, palette.card);
        painter.round_rect_stroke(&mut canvas, full, 4.0, 1.0, palette.explicit_border);
        let style = painter.small();
        let line_height = canvas.measure_text("Ag", style).height;
        for (index, line) in lines.iter().enumerate() {
            let rect = Rect::from_xywh(
                PAD_X,
                PAD_Y + index as f32 * line_height,
                size.width - PAD_X * 2.0,
                line_height,
            );
            painter.text(
                &mut canvas,
                rect,
                line,
                style,
                TextAlign::Left,
                palette.text,
            );
        }
    }
    let _ = conn.put_image(
        ImageFormat::Z_PIXMAP,
        window,
        gc,
        px_w,
        px_h,
        0,
        0,
        0,
        depth,
        &buffer,
    );
    let _ = conn.map_window(window);
    let _ = conn.flush();
    Some(TipWindow { window })
}

/// Destroy a tip window.
pub(crate) fn destroy(conn: &RustConnection, window: Window) {
    let _ = conn.destroy_window(window);
    let _ = conn.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pointer_tip_flips_before_the_edges() {
        let screen = (1280, 800);
        let size = (200, 30);
        assert_eq!(place_pointer((100, 100), size, screen, 1.0), (108, 114));
        // Near the right/bottom edge the tip flips to the other side.
        assert_eq!(
            place_pointer((1200, 780), size, screen, 1.0),
            (1200 - 200 - 8, 780 - 30 - 14)
        );
        // And stays on screen even then.
        let placed = place_pointer((1279, 799), (400, 60), screen, 1.0);
        assert!(placed.0 >= 4 && placed.1 >= 4);
        assert!(placed.0 + 400 <= 1280 && placed.1 + 60 <= 800);
    }

    #[test]
    fn a_widget_tip_sits_below_and_flips_above() {
        let screen = (1280, 800);
        let size = (120, 24);
        assert_eq!(
            place_widget([40, 50, 160, 90], size, screen, 1.0),
            (40, 98)
        );
        // A widget almost at the bottom flips the tip above itself.
        let flipped = place_widget([40, 760, 160, 790], size, screen, 1.0);
        assert_eq!(flipped, (40, 760 - 24 - 8));
    }
}
