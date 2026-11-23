// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Basic controls: buttons, toggles, segments, tabs, sliders, progress, pager,
//! color swatches.

use crate::backend::TextAlign;
use crate::color::Color;
use crate::geometry::{Point, Rect};
use crate::theme::Palette;
use crate::widget::{Widget, WidgetId, WidgetInput, WidgetPaint, WidgetState};

fn state_fill(pal: &Palette, state: &WidgetState, primary: bool) -> Color {
    if !state.enabled {
        pal.button_disabled
    } else if state.pressed {
        pal.button_pressed
    } else if state.hovered {
        if primary {
            pal.button_active_hover
        } else {
            pal.button_hover
        }
    } else if primary {
        pal.button_active
    } else {
        pal.button_bg
    }
}

fn state_text(pal: &Palette, state: &WidgetState, primary: bool) -> Color {
    if !state.enabled {
        pal.text_disabled
    } else if primary || state.pressed || state.hovered {
        pal.accent_text
    } else {
        pal.text
    }
}

pub struct Button<M> {
    id: WidgetId,
    rect: Rect,
    label: String,
    glyph: Option<char>,
    primary: bool,
    enabled: bool,
    message: M,
}

impl<M> Button<M> {
    pub fn new(id: &'static str, label: impl Into<String>, message: M) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 120.0, 36.0),
            label: label.into(),
            glyph: None,
            primary: false,
            enabled: true,
            message,
        }
    }

    pub fn glyph(mut self, glyph: char) -> Self {
        self.glyph = Some(glyph);
        self
    }

    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

impl<M: Clone> Widget<M> for Button<M> {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let pal = &ctx.palette;
        ctx.canvas.fill_rect(self.rect, state_fill(pal, state, self.primary));
        let color = state_text(pal, state, self.primary);
        match self.glyph {
            Some(glyph) => {
                let glyph_rect = Rect::new(
                    self.rect.left + 8.0,
                    self.rect.top,
                    self.rect.left + 34.0,
                    self.rect.bottom,
                );
                let mut buf = [0u16; 2];
                let text = String::from_utf16_lossy(&*glyph.encode_utf16(&mut buf));
                ctx.painter.text(
                    &mut *ctx.canvas,
                    glyph_rect,
                    &text,
                    ctx.painter.glyph(),
                    TextAlign::Center,
                    color,
                );
                let label_rect = Rect::new(
                    glyph_rect.right,
                    self.rect.top,
                    self.rect.right - 6.0,
                    self.rect.bottom,
                );
                ctx.painter.text(
                    &mut *ctx.canvas,
                    label_rect,
                    &self.label,
                    ctx.painter.small(),
                    TextAlign::Left,
                    color,
                );
            }
            None => {
                ctx.painter.text(
                    &mut *ctx.canvas,
                    self.rect.inset(10.0, 0.0),
                    &self.label,
                    ctx.painter.small(),
                    TextAlign::Center,
                    color,
                );
            }
        }
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        match input {
            WidgetInput::ClickAt(_) | WidgetInput::Activate if self.enabled => {
                Some(self.message.clone())
            }
            _ => None,
        }
    }

    fn set_label(&mut self, label: String) {
        self.label = label;
    }
}

pub struct Toggle<M> {
    id: WidgetId,
    rect: Rect,
    label: String,
    on: bool,
    enabled: bool,
    on_change: Box<dyn Fn(bool) -> M>,
}

impl<M> Toggle<M> {
    pub fn new(
        id: &'static str,
        label: impl Into<String>,
        on: bool,
        on_change: impl Fn(bool) -> M + 'static,
    ) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 160.0, 36.0),
            label: label.into(),
            on,
            enabled: true,
            on_change: Box::new(on_change),
        }
    }
}

impl<M> Widget<M> for Toggle<M> {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn set_toggle(&mut self, on: bool) {
        self.on = on;
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let pal = &ctx.palette;
        let track_w = 44.0;
        let track_h = 22.0;
        let track = Rect::new(
            self.rect.right - track_w,
            self.rect.center().y - track_h * 0.5,
            self.rect.right,
            self.rect.center().y + track_h * 0.5,
        );
        let label_rect = Rect::new(
            self.rect.left,
            self.rect.top,
            track.left - 10.0,
            self.rect.bottom,
        );
        ctx.painter.text(
            &mut *ctx.canvas,
            label_rect,
            &self.label,
            ctx.painter.small(),
            TextAlign::Left,
            if self.enabled { pal.text } else { pal.text_disabled },
        );
        let track_color = if !self.enabled {
            pal.button_disabled
        } else if self.on {
            pal.accent
        } else if state.hovered {
            pal.button_hover
        } else {
            pal.button_bg
        };
        ctx.canvas.fill_rect(track, track_color);
        let knob = Rect::from_xywh(
            if self.on {
                track.right - 20.0
            } else {
                track.left + 2.0
            },
            track.top + 2.0,
            18.0,
            18.0,
        );
        let knob_color = if self.enabled {
            if self.on { pal.background } else { pal.muted }
        } else {
            pal.text_disabled
        };
        ctx.canvas.fill_rect(knob, knob_color);
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        match input {
            WidgetInput::ClickAt(_) | WidgetInput::Activate if self.enabled => {
                self.on = !self.on;
                Some((self.on_change)(self.on))
            }
            _ => None,
        }
    }
}

pub struct Segmented<M> {
    id: WidgetId,
    rect: Rect,
    options: Vec<&'static str>,
    selected: usize,
    enabled: bool,
    on_select: Box<dyn Fn(usize) -> M>,
}

impl<M> Segmented<M> {
    pub fn new(
        id: &'static str,
        options: &[&'static str],
        selected: usize,
        on_select: impl Fn(usize) -> M + 'static,
    ) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 300.0, 32.0),
            options: options.to_vec(),
            selected,
            enabled: true,
            on_select: Box::new(on_select),
        }
    }

    fn cell_at(&self, pos: Point) -> Option<usize> {
        if self.options.is_empty() || !self.rect.contains_point(pos) {
            return None;
        }
        let cell = self.rect.width() / self.options.len() as f32;
        let index = ((pos.x - self.rect.left) / cell).floor().max(0.0) as usize;
        Some(index.min(self.options.len() - 1))
    }
}

impl<M> Widget<M> for Segmented<M> {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_selected(&mut self, index: usize) {
        self.selected = index;
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let pal = &ctx.palette;
        if self.options.is_empty() {
            return;
        }
        let cell = self.rect.width() / self.options.len() as f32;
        for (index, label) in self.options.iter().enumerate() {
            let cell_rect = Rect::new(
                self.rect.left + index as f32 * cell,
                self.rect.top,
                self.rect.left + (index + 1) as f32 * cell - 1.0,
                self.rect.bottom,
            );
            let selected = index == self.selected;
            let fill = if !self.enabled {
                pal.button_disabled
            } else if selected {
                pal.button_active
            } else if state.hovered {
                pal.button_bg
            } else {
                pal.background
            };
            ctx.canvas
                .frame(cell_rect, pal.divider, fill);
            let color = if selected {
                pal.accent_text
            } else if self.enabled {
                pal.muted
            } else {
                pal.text_disabled
            };
            ctx.painter.text(
                &mut *ctx.canvas,
                cell_rect,
                label,
                ctx.painter.small(),
                TextAlign::Center,
                color,
            );
        }
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        if !self.enabled {
            return None;
        }
        match input {
            WidgetInput::ClickAt(pos) => {
                let index = self.cell_at(pos)?;
                self.selected = index;
                Some((self.on_select)(index))
            }
            WidgetInput::Activate => Some((self.on_select)(self.selected)),
            _ => None,
        }
    }
}

pub struct Tabs<M> {
    id: WidgetId,
    rect: Rect,
    labels: Vec<&'static str>,
    selected: usize,
    enabled: bool,
    on_select: Box<dyn Fn(usize) -> M>,
}

impl<M> Tabs<M> {
    pub fn new(
        id: &'static str,
        labels: &[&'static str],
        selected: usize,
        on_select: impl Fn(usize) -> M + 'static,
    ) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 360.0, 32.0),
            labels: labels.to_vec(),
            selected,
            enabled: true,
            on_select: Box::new(on_select),
        }
    }

    fn cell_at(&self, pos: Point) -> Option<usize> {
        if self.labels.is_empty() || !self.rect.contains_point(pos) {
            return None;
        }
        let cell = self.rect.width() / self.labels.len() as f32;
        let index = ((pos.x - self.rect.left) / cell).floor().max(0.0) as usize;
        Some(index.min(self.labels.len() - 1))
    }
}

impl<M> Widget<M> for Tabs<M> {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_selected(&mut self, index: usize) {
        self.selected = index;
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let pal = &ctx.palette;
        if self.labels.is_empty() {
            return;
        }
        let cell = self.rect.width() / self.labels.len() as f32;
        ctx.canvas.fill_rect(
            Rect::new(self.rect.left, self.rect.bottom - 1.0, self.rect.right, self.rect.bottom),
            pal.divider,
        );
        for (index, label) in self.labels.iter().enumerate() {
            let cell_rect = Rect::new(
                self.rect.left + index as f32 * cell,
                self.rect.top,
                self.rect.left + (index + 1) as f32 * cell,
                self.rect.bottom - 2.0,
            );
            let selected = index == self.selected;
            if selected {
                ctx.canvas.fill_rect(
                    Rect::new(
                        cell_rect.left + 8.0,
                        cell_rect.bottom,
                        cell_rect.right - 8.0,
                        self.rect.bottom,
                    ),
                    pal.accent,
                );
            }
            let color = if selected {
                pal.text
            } else if self.enabled {
                pal.muted
            } else {
                pal.text_disabled
            };
            ctx.painter.text(
                &mut *ctx.canvas,
                cell_rect,
                label,
                ctx.painter.small(),
                TextAlign::Center,
                color,
            );
        }
        let _ = state;
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        if !self.enabled {
            return None;
        }
        match input {
            WidgetInput::ClickAt(pos) => {
                let index = self.cell_at(pos)?;
                self.selected = index;
                Some((self.on_select)(index))
            }
            WidgetInput::Activate => Some((self.on_select)(self.selected)),
            _ => None,
        }
    }
}

pub struct Slider<M> {
    id: WidgetId,
    rect: Rect,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    enabled: bool,
    dragging: bool,
    preview: f32,
    on_change: Box<dyn Fn(f32) -> M>,
}

impl<M> Slider<M> {
    pub fn new(
        id: &'static str,
        value: f32,
        range: std::ops::RangeInclusive<f32>,
        on_change: impl Fn(f32) -> M + 'static,
    ) -> Self {
        let (min, max) = (*range.start(), *range.end());
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 240.0, 32.0),
            value: value.clamp(min, max),
            min,
            max,
            step: (max - min) / 100.0,
            enabled: true,
            dragging: false,
            preview: value.clamp(min, max),
            on_change: Box::new(on_change),
        }
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    fn span(&self) -> f32 {
        (self.max - self.min).max(f32::EPSILON)
    }

    fn value_at(&self, x: f32) -> f32 {
        let inner_left = self.rect.left + 8.0;
        let inner_right = self.rect.right - 8.0;
        let t = ((x - inner_left) / (inner_right - inner_left).max(1.0)).clamp(0.0, 1.0);
        self.min + t * self.span()
    }

    fn shown(&self) -> f32 {
        if self.dragging {
            self.preview
        } else {
            self.value
        }
    }
}

impl<M> Widget<M> for Slider<M> {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn preferred_height(&self, _width: f32) -> f32 {
        32.0
    }

    fn adjustable(&self) -> bool {
        true
    }

    fn repaint_on_move(&self) -> bool {
        true
    }

    fn set_value(&mut self, value: f32) {
        self.value = value.clamp(self.min, self.max);
        self.preview = self.value;
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let pal = &ctx.palette;
        let center_y = self.rect.center().y;
        let thickness = if state.hovered || state.pressed || state.adjusting {
            6.0
        } else {
            4.0
        };
        let track = Rect::new(
            self.rect.left + 8.0,
            center_y - thickness * 0.5,
            self.rect.right - 8.0,
            center_y + thickness * 0.5,
        );
        ctx.canvas
            .fill_rect(track, if self.enabled { pal.scroll_track } else { pal.button_disabled });
        let ratio = ((self.shown() - self.min) / self.span()).clamp(0.0, 1.0);
        let filled = Rect::new(
            track.left,
            track.top,
            track.left + track.width() * ratio,
            track.bottom,
        );
        ctx.canvas.fill_rect(
            filled,
            if self.enabled { pal.accent } else { pal.text_disabled },
        );
        let knob_size = if state.hovered || state.pressed { 16.0 } else { 12.0 };
        let knob_x = track.left + track.width() * ratio;
        let knob = Rect::new(
            knob_x - knob_size * 0.5,
            center_y - knob_size * 0.5,
            knob_x + knob_size * 0.5,
            center_y + knob_size * 0.5,
        );
        ctx.canvas.fill_rect(
            knob,
            if self.enabled { pal.text } else { pal.text_disabled },
        );
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        if !self.enabled {
            return None;
        }
        match input {
            WidgetInput::PressAt(pos) => {
                self.dragging = true;
                self.preview = self.value_at(pos.x);
                None
            }
            WidgetInput::DragTo(pos) => {
                if self.dragging {
                    self.preview = self.value_at(pos.x);
                }
                None
            }
            WidgetInput::ReleaseAt(pos) => {
                if !self.dragging {
                    return None;
                }
                self.dragging = false;
                self.value = self.value_at(pos.x);
                self.preview = self.value;
                Some((self.on_change)(self.value))
            }
            WidgetInput::Step(direction) => {
                let value = (self.value + self.step * direction as f32).clamp(self.min, self.max);
                if (value - self.value).abs() < f32::EPSILON {
                    return None;
                }
                self.value = value;
                self.preview = value;
                Some((self.on_change)(value))
            }
            _ => None,
        }
    }
}

pub struct ProgressBar {
    id: WidgetId,
    rect: Rect,
    value: f32,
    label: String,
}

impl ProgressBar {
    pub fn new(id: &'static str, value: f32) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 200.0, 28.0),
            value: value.clamp(0.0, 1.0),
            label: String::new(),
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }
}

impl<M> Widget<M> for ProgressBar {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn focusable(&self) -> bool {
        false
    }

    fn set_progress(&mut self, value: f32) {
        self.value = value.clamp(0.0, 1.0);
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, _state: &WidgetState) {
        let pal = &ctx.palette;
        let track = Rect::new(
            self.rect.left,
            self.rect.center().y - 3.0,
            self.rect.right,
            self.rect.center().y + 3.0,
        );
        ctx.canvas.fill_rect(track, pal.scroll_track);
        ctx.canvas.fill_rect(
            Rect::new(track.left, track.top, track.left + track.width() * self.value, track.bottom),
            pal.accent,
        );
        if !self.label.is_empty() {
            ctx.painter.text(
                &mut *ctx.canvas,
                self.rect,
                &self.label,
                ctx.painter.small(),
                TextAlign::Right,
                pal.muted,
            );
        }
    }

    fn input(&mut self, _input: WidgetInput) -> Option<M> {
        None
    }
}

pub struct Pager<M> {
    id: WidgetId,
    rect: Rect,
    page: usize,
    pages: usize,
    enabled: bool,
    label: String,
    on_nav: Box<dyn Fn(i32) -> M>,
}

impl<M> Pager<M> {
    pub fn new(
        id: &'static str,
        page: usize,
        pages: usize,
        on_nav: impl Fn(i32) -> M + 'static,
    ) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 360.0, 32.0),
            page,
            pages: pages.max(1),
            enabled: true,
            label: String::new(),
            on_nav: Box::new(on_nav),
        }
    }

    fn refresh_label(&mut self) {
        self.label = format!("第 {} / {} 页", self.page + 1, self.pages);
    }

    fn zones(&self) -> (Rect, Rect) {
        let width = 80.0_f32.min(self.rect.width() * 0.3);
        (
            Rect::new(self.rect.left, self.rect.top, self.rect.left + width, self.rect.bottom),
            Rect::new(self.rect.right - width, self.rect.top, self.rect.right, self.rect.bottom),
        )
    }
}

impl<M> Widget<M> for Pager<M> {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_selected(&mut self, page: usize) {
        self.page = page;
        self.refresh_label();
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let pal = &ctx.palette;
        let (prev, next) = self.zones();
        let can_prev = self.enabled && self.page > 0;
        let can_next = self.enabled && self.page + 1 < self.pages;
        let prev_state = WidgetState {
            enabled: can_prev,
            hovered: state.hovered,
            ..Default::default()
        };
        let next_state = WidgetState {
            enabled: can_next,
            hovered: state.hovered,
            ..Default::default()
        };
        for (zone, label, zone_state) in [
            (prev, "上一页", prev_state),
            (next, "下一页", next_state),
        ] {
            ctx.canvas.fill_rect(
                zone,
                if zone_state.enabled {
                    pal.button_bg
                } else {
                    pal.button_disabled
                },
            );
            ctx.painter.text(
                &mut *ctx.canvas,
                zone,
                label,
                ctx.painter.small(),
                TextAlign::Center,
                if zone_state.enabled {
                    pal.text
                } else {
                    pal.text_disabled
                },
            );
        }
        ctx.painter.text(
            &mut *ctx.canvas,
            Rect::new(prev.right, self.rect.top, next.left, self.rect.bottom),
            &self.label,
            ctx.painter.small(),
            TextAlign::Center,
            pal.muted,
        );
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        if !self.enabled {
            return None;
        }
        let (prev, next) = self.zones();
        match input {
            WidgetInput::ClickAt(pos) => {
                if pos.x <= prev.right && self.page > 0 {
                    Some((self.on_nav)(-1))
                } else if pos.x >= next.left && self.page + 1 < self.pages {
                    Some((self.on_nav)(1))
                } else {
                    None
                }
            }
            WidgetInput::Activate => Some((self.on_nav)(1)),
            _ => None,
        }
    }
}

pub struct ColorSwatch {
    id: WidgetId,
    rect: Rect,
    color: Color,
    label: String,
}

impl ColorSwatch {
    pub fn new(id: &'static str, color: Color, label: impl Into<String>) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 120.0, 32.0),
            color,
            label: label.into(),
        }
    }
}

impl<M> Widget<M> for ColorSwatch {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn focusable(&self) -> bool {
        false
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, _state: &WidgetState) {
        let pal = &ctx.palette;
        let swatch = Rect::new(self.rect.left, self.rect.top, self.rect.left + 40.0, self.rect.bottom);
        ctx.canvas.frame(swatch, pal.explicit_border, self.color);
        let text_color = if self.color.luminance() > 0.55 {
            Color::new(20, 20, 20)
        } else {
            Color::new(240, 240, 240)
        };
        ctx.painter.text(
            &mut *ctx.canvas,
            swatch.inset(4.0, 0.0),
            &self.label,
            ctx.painter.small(),
            TextAlign::Center,
            text_color,
        );
    }

    fn input(&mut self, _input: WidgetInput) -> Option<M> {
        None
    }
}
