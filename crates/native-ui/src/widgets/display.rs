// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Display-only widgets: section titles, cards, stat blocks, empty states and
//! toasts. They never emit messages.

use crate::backend::TextAlign;
use crate::geometry::{Rect, Size};
use crate::widget::{Widget, WidgetId, WidgetInput, WidgetPaint, WidgetState};

pub struct SectionTitle {
    id: WidgetId,
    rect: Rect,
    label: String,
}

impl SectionTitle {
    pub fn new(id: &'static str, label: impl Into<String>) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 200.0, 24.0),
            label: label.into(),
        }
    }
}

impl<M> Widget<M> for SectionTitle {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn preferred_height(&self, _width: f32) -> f32 {
        24.0
    }

    fn focusable(&self) -> bool {
        false
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, _state: &WidgetState) {
        ctx.painter.text(
            &mut *ctx.canvas,
            self.rect,
            &self.label,
            ctx.painter.small(),
            TextAlign::Left,
            ctx.palette.muted,
        );
    }

    fn input(&mut self, _input: WidgetInput) -> Option<M> {
        None
    }
}

pub struct Card {
    id: WidgetId,
    rect: Rect,
    title: String,
    body: String,
}

impl Card {
    pub fn new(id: &'static str, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 240.0, 96.0),
            title: title.into(),
            body: body.into(),
        }
    }
}

impl<M> Widget<M> for Card {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn preferred_height(&self, _width: f32) -> f32 {
        96.0
    }

    fn focusable(&self) -> bool {
        false
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, _state: &WidgetState) {
        let pal = &ctx.palette;
        ctx.canvas.frame(self.rect, pal.divider, pal.card);
        ctx.painter.text(
            &mut *ctx.canvas,
            Rect::new(
                self.rect.left + 14.0,
                self.rect.top + 10.0,
                self.rect.right - 14.0,
                self.rect.top + 34.0,
            ),
            &self.title,
            ctx.painter.body(),
            TextAlign::Left,
            pal.text,
        );
        ctx.painter.text(
            &mut *ctx.canvas,
            Rect::new(
                self.rect.left + 14.0,
                self.rect.top + 38.0,
                self.rect.right - 14.0,
                self.rect.bottom - 10.0,
            ),
            &self.body,
            ctx.painter.small(),
            TextAlign::Left,
            pal.muted,
        );
    }

    fn input(&mut self, _input: WidgetInput) -> Option<M> {
        None
    }
}

pub struct StatCard {
    id: WidgetId,
    rect: Rect,
    value: String,
    label: String,
}

impl StatCard {
    pub fn new(id: &'static str, value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 140.0, 72.0),
            value: value.into(),
            label: label.into(),
        }
    }

    pub fn set_value(&mut self, value: impl Into<String>) {
        self.value = value.into();
    }
}

impl<M> Widget<M> for StatCard {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn preferred_height(&self, _width: f32) -> f32 {
        72.0
    }

    fn focusable(&self) -> bool {
        false
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, _state: &WidgetState) {
        let pal = &ctx.palette;
        ctx.canvas.frame(self.rect, pal.divider, pal.card);
        ctx.painter.text(
            &mut *ctx.canvas,
            Rect::new(
                self.rect.left + 12.0,
                self.rect.top + 8.0,
                self.rect.right - 12.0,
                self.rect.top + 44.0,
            ),
            &self.value,
            ctx.painter.title(),
            TextAlign::Left,
            pal.accent_text,
        );
        ctx.painter.text(
            &mut *ctx.canvas,
            Rect::new(
                self.rect.left + 12.0,
                self.rect.top + 46.0,
                self.rect.right - 12.0,
                self.rect.bottom - 6.0,
            ),
            &self.label,
            ctx.painter.small(),
            TextAlign::Left,
            pal.muted,
        );
    }

    fn set_label(&mut self, value: String) {
        self.value = value;
    }

    fn input(&mut self, _input: WidgetInput) -> Option<M> {
        None
    }
}

pub struct EmptyState {
    id: WidgetId,
    rect: Rect,
    title: String,
    hint: String,
}

impl EmptyState {
    pub fn new(id: &'static str, title: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 320.0, 120.0),
            title: title.into(),
            hint: hint.into(),
        }
    }
}

impl<M> Widget<M> for EmptyState {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn preferred_height(&self, _width: f32) -> f32 {
        120.0
    }

    fn focusable(&self) -> bool {
        false
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, _state: &WidgetState) {
        let pal = &ctx.palette;
        let center = self.rect.center();
        let title = Rect::new(
            self.rect.left,
            center.y - 28.0,
            self.rect.right,
            center.y - 4.0,
        );
        let hint = Rect::new(
            self.rect.left,
            center.y,
            self.rect.right,
            center.y + 24.0,
        );
        ctx.painter.text(
            &mut *ctx.canvas,
            title,
            &self.title,
            ctx.painter.body(),
            TextAlign::Center,
            pal.text,
        );
        ctx.painter.text(
            &mut *ctx.canvas,
            hint,
            &self.hint,
            ctx.painter.small(),
            TextAlign::Center,
            pal.muted,
        );
    }

    fn input(&mut self, _input: WidgetInput) -> Option<M> {
        None
    }
}

pub struct Toast {
    id: WidgetId,
    rect: Rect,
    text: String,
    error: bool,
    visible: bool,
}

impl Toast {
    pub fn new(id: &'static str) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 320.0, 44.0),
            text: String::new(),
            error: false,
            visible: false,
        }
    }

    pub fn show(&mut self, text: impl Into<String>, error: bool) {
        self.text = text.into();
        self.error = error;
        self.visible = true;
    }

    pub fn hide(&mut self) {
        self.visible = false;
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }
}

impl<M> Widget<M> for Toast {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }

    fn preferred_height(&self, _width: f32) -> f32 {
        44.0
    }

    fn focusable(&self) -> bool {
        false
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    fn set_message(&mut self, text: String, error: bool) {
        self.text = text;
        self.error = error;
        self.visible = true;
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, _state: &WidgetState) {
        if !self.visible {
            return;
        }
        let pal = &ctx.palette;
        ctx.canvas.fill_rect(self.rect, pal.card);
        ctx.canvas.fill_rect(
            Rect::new(self.rect.left, self.rect.top, self.rect.left + 3.0, self.rect.bottom),
            if self.error { pal.explicit_border } else { pal.accent },
        );
        ctx.painter.text(
            &mut *ctx.canvas,
            self.rect.inset(14.0, 0.0),
            &self.text,
            ctx.painter.small(),
            TextAlign::Left,
            pal.text,
        );
    }

    fn input(&mut self, _input: WidgetInput) -> Option<M> {
        None
    }
}

/// Convenience: a toast sized to fit a text run.
pub fn toast_size(painter: &crate::painter::Painter, canvas: &mut dyn crate::backend::Canvas, text: &str) -> Size {
    let measured = canvas.measure_text(text, painter.small());
    Size::new((measured.width + 36.0).clamp(160.0, 520.0), 44.0)
}
