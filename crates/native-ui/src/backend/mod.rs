// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Rendering backend abstraction.
//!
//! Everything platform-specific sits behind these traits. The public API only
//! uses the neutral types re-exported here, so adding a software-raster or GPU
//! backend later does not change a single call site.
//!
//! Dispatch happens once per draw call (tens to a few hundred per frame), not
//! per widget, so the `dyn` indirection is negligible. If a future backend
//! needs monomorphization, `Painter` can be parameterized over `Canvas`.

use std::sync::Arc;

use crate::color::Color;
use crate::geometry::{Rect, Size};

#[cfg(all(windows, feature = "gdi"))]
pub mod gdi;

/// Font weight, mapped to platform-specific numeric weights by the backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontWeight {
    Normal,
    Medium,
    Semibold,
    Bold,
}

impl FontWeight {
    /// Win32 logical weight.
    pub const fn to_windows(self) -> i32 {
        match self {
            FontWeight::Normal => 400,
            FontWeight::Medium => 500,
            FontWeight::Semibold => 600,
            FontWeight::Bold => 700,
        }
    }
}

/// Which typeface a text run uses.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontFace {
    /// The theme's UI family (falls back to Microsoft YaHei UI).
    Ui,
    /// Segoe MDL2 Assets, for monochrome icon glyphs.
    Glyph,
    /// An explicit family chosen by the application.
    Named(Arc<str>),
}

/// A text style. Constructed once per theme, borrowed by every draw call.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    /// Font size in DIPs (already scaled by the theme).
    pub size: f32,
    pub weight: FontWeight,
    pub italic: bool,
    pub face: FontFace,
}

impl TextStyle {
    pub fn ui(size: f32) -> Self {
        Self {
            size,
            weight: FontWeight::Normal,
            italic: false,
            face: FontFace::Ui,
        }
    }

    pub fn glyph(size: f32) -> Self {
        Self {
            size,
            weight: FontWeight::Normal,
            italic: false,
            face: FontFace::Glyph,
        }
    }

    pub fn with_weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }
}

/// Horizontal text alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Stable identity of an image in the backend cache (e.g. a cover revision).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageId(pub u64);

/// Borrowed RGBA pixels. The backend converts and caches them by [`ImageId`];
/// the data is only read on a cache miss.
#[derive(Clone, Copy)]
pub struct ImageData<'a> {
    pub rgba: &'a [u8],
    pub width: u32,
    pub height: u32,
}

/// A drawing surface for one paint pass.
///
/// All coordinates are DIPs. The backend owns brush/font/image caches, so the
/// implementation must live for the lifetime of the window, not one frame.
pub trait Canvas {
    /// Device scale (DPI / 96).
    fn scale(&self) -> f32;

    /// DPI value (96 at 100%).
    fn dpi(&self) -> f32;

    fn fill_rect(&mut self, rect: Rect, color: Color);

    /// A 1 DIP border with an inner background fill.
    fn frame(&mut self, rect: Rect, border: Color, background: Color) {
        self.fill_rect(rect, border);
        self.fill_rect(rect.inset(1.0, 1.0), background);
    }

    fn text(
        &mut self,
        rect: Rect,
        text: &str,
        style: &TextStyle,
        align: TextAlign,
        color: Color,
    );

    /// Measured size of a single line in DIPs.
    fn measure_text(&mut self, text: &str, style: &TextStyle) -> Size;

    fn ellipse(&mut self, rect: Rect, color: Color);

    fn vertical_gradient(&mut self, rect: Rect, top: Color, bottom: Color);

    /// Draw an image scaled into `rect`. With `crop_square`, the source is
    /// center-cropped to a square first (covers and thumbnails).
    fn image(&mut self, rect: Rect, crop_square: bool, id: ImageId, data: ImageData<'_>);

    fn push_clip(&mut self, rect: Rect);

    fn pop_clip(&mut self);
}
