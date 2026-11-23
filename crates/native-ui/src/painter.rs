// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Theme-aware paint helpers over a [`Canvas`].
//!
//! The painter owns the resolved palette and the text styles for the current
//! theme. It holds no per-frame state and never allocates while painting; the
//! backend owns all caches.

use std::sync::Arc;

use crate::backend::{Canvas, FontFace, FontWeight, TextAlign, TextStyle};
use crate::color::Color;
use crate::geometry::Rect;
use crate::theme::{Palette, ThemeSettings};

pub struct Painter {
    palette: Palette,
    settings: ThemeSettings,
    body: TextStyle,
    small: TextStyle,
    title: TextStyle,
    brand: TextStyle,
    glyph: TextStyle,
    glyph_large: TextStyle,
    glyph_huge: TextStyle,
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}

impl Painter {
    pub fn new() -> Self {
        let settings = ThemeSettings::default();
        let palette = Palette::new(&settings, true);
        let (body, small, title, brand, glyph, glyph_large, glyph_huge) = styles(&settings);
        Self {
            palette,
            settings,
            body,
            small,
            title,
            brand,
            glyph,
            glyph_large,
            glyph_huge,
        }
    }

    pub fn settings(&self) -> &ThemeSettings {
        &self.settings
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Install a palette without touching the text styles (owner-draw hooks).
    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
    }

    /// Rebuild palette and styles. Returns true when the text styles changed,
    /// so the caller can drop cached fonts.
    pub fn set_theme(&mut self, settings: &ThemeSettings, dark: bool) -> bool {
        let restyle = self.settings != *settings;
        self.palette = Palette::new(settings, dark);
        if restyle {
            self.settings = settings.clone();
            (self.body, self.small, self.title, self.brand, self.glyph, self.glyph_large, self.glyph_huge) =
                styles(settings);
        }
        restyle
    }

    pub fn body(&self) -> &TextStyle {
        &self.body
    }

    pub fn small(&self) -> &TextStyle {
        &self.small
    }

    pub fn title(&self) -> &TextStyle {
        &self.title
    }

    pub fn brand(&self) -> &TextStyle {
        &self.brand
    }

    pub fn glyph(&self) -> &TextStyle {
        &self.glyph
    }

    pub fn glyph_large(&self) -> &TextStyle {
        &self.glyph_large
    }

    pub fn glyph_huge(&self) -> &TextStyle {
        &self.glyph_huge
    }

    /// A one-off UI style at an explicit size (page-specific headings).
    pub fn ui_style(&self, size: f32) -> TextStyle {
        let mut style = self.body.clone();
        style.size = size * self.settings.font_scale();
        style
    }

    pub fn fill(&self, canvas: &mut dyn Canvas, rect: Rect, color: Color) {
        canvas.fill_rect(rect, color);
    }

    pub fn frame(&self, canvas: &mut dyn Canvas, rect: Rect, border: Color, background: Color) {
        canvas.frame(rect, border, background);
    }

    pub fn text(
        &self,
        canvas: &mut dyn Canvas,
        rect: Rect,
        text: &str,
        style: &TextStyle,
        align: TextAlign,
        color: Color,
    ) {
        canvas.text(rect, text, style, align, color);
    }
}

fn styles(
    settings: &ThemeSettings,
) -> (
    TextStyle,
    TextStyle,
    TextStyle,
    TextStyle,
    TextStyle,
    TextStyle,
    TextStyle,
) {
    let scale = settings.font_scale();
    let face = match settings.font_family.as_deref() {
        Some(name) if !name.trim().is_empty() => FontFace::Named(Arc::from(name)),
        _ => FontFace::Ui,
    };
    let ui = |size: f32, weight: FontWeight| TextStyle {
        size: size * scale,
        weight,
        italic: false,
        face: face.clone(),
    };
    (
        ui(13.5, FontWeight::Normal),
        ui(11.5, FontWeight::Normal),
        ui(20.0, FontWeight::Bold),
        ui(12.0, FontWeight::Semibold),
        TextStyle::glyph(15.0),
        TextStyle::glyph(18.0),
        TextStyle::glyph(24.0),
    )
}
