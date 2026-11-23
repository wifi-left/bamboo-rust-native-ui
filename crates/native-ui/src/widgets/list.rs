// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Virtualized list: only visible rows are painted, and the widget owns its
//! scroll offset, wheel handling, row hover/press and an integrated scrollbar.

use crate::backend::TextAlign;
use crate::geometry::{Point, Rect};
use crate::widget::{Row, Widget, WidgetId, WidgetInput, WidgetPaint, WidgetState};

const SCROLLBAR_WIDTH: f32 = 10.0;
const MIN_THUMB: f32 = 24.0;

pub struct ListView<M> {
    id: WidgetId,
    rect: Rect,
    rows: Vec<Row>,
    row_height: f32,
    scroll: f32,
    hover_row: Option<usize>,
    press_row: Option<usize>,
    scroll_drag: Option<f32>,
    selected: usize,
    on_activate: Option<Box<dyn Fn(usize) -> M>>,
}

impl<M> ListView<M> {
    pub fn new(id: &'static str) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 320.0, 360.0),
            rows: Vec::new(),
            row_height: 44.0,
            scroll: 0.0,
            hover_row: None,
            press_row: None,
            scroll_drag: None,
            selected: 0,
            on_activate: None,
        }
    }

    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height.max(24.0);
        self
    }

    pub fn on_activate(mut self, handler: impl Fn(usize) -> M + 'static) -> Self {
        self.on_activate = Some(Box::new(handler));
        self
    }

    fn content_height(&self) -> f32 {
        self.rows.len() as f32 * self.row_height
    }

    fn max_scroll(&self) -> f32 {
        (self.content_height() - self.rect.height()).max(0.0)
    }

    fn has_scrollbar(&self) -> bool {
        self.max_scroll() > 0.5
    }

    fn list_rect(&self) -> Rect {
        if self.has_scrollbar() {
            Rect::new(
                self.rect.left,
                self.rect.top,
                self.rect.right - SCROLLBAR_WIDTH,
                self.rect.bottom,
            )
        } else {
            self.rect
        }
    }

    fn scrollbar_rect(&self) -> Rect {
        Rect::new(
            self.rect.right - SCROLLBAR_WIDTH,
            self.rect.top,
            self.rect.right,
            self.rect.bottom,
        )
    }

    fn thumb_rect(&self) -> Option<Rect> {
        if !self.has_scrollbar() {
            return None;
        }
        let track = self.scrollbar_rect();
        let viewport = track.height();
        let content = self.content_height();
        let thumb_h = (viewport * viewport / content).max(MIN_THUMB).min(viewport);
        let t = if self.max_scroll() > 0.0 {
            (self.scroll / self.max_scroll()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let top = track.top + (viewport - thumb_h) * t;
        Some(Rect::new(track.left + 2.0, top, track.right - 2.0, top + thumb_h))
    }

    fn row_at(&self, pos: Point) -> Option<usize> {
        if self.rows.is_empty() || !self.list_rect().contains_point(pos) {
            return None;
        }
        let y = pos.y - self.rect.top + self.scroll;
        if y < 0.0 {
            return None;
        }
        let index = (y / self.row_height).floor() as usize;
        (index < self.rows.len()).then_some(index)
    }

    fn visible_range(&self) -> (usize, usize) {
        if self.rows.is_empty() {
            return (0, 0);
        }
        let start = (self.scroll / self.row_height).floor().max(0.0) as usize;
        let rows = (self.rect.height() / self.row_height).ceil() as usize + 1;
        let end = (start + rows).min(self.rows.len());
        (start.min(self.rows.len()), end)
    }

    fn clamp_scroll(&mut self) {
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    fn scroll_to_selected(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let selected = self.selected.min(self.rows.len() - 1);
        let top = selected as f32 * self.row_height;
        let bottom = top + self.row_height;
        if top < self.scroll {
            self.scroll = top;
        } else if bottom > self.scroll + self.rect.height() {
            self.scroll = bottom - self.rect.height();
        }
        self.clamp_scroll();
    }

    fn drag_thumb(&mut self, pos: Point, offset: f32) {
        let Some(thumb) = self.thumb_rect() else {
            return;
        };
        let track = self.scrollbar_rect();
        let range = (track.height() - thumb.height()).max(1.0);
        let t = ((pos.y - offset - track.top) / range).clamp(0.0, 1.0);
        self.scroll = t * self.max_scroll();
    }
}

impl<M> Widget<M> for ListView<M> {
    fn id(&self) -> WidgetId {
        self.id
    }

    fn rect(&self) -> Rect {
        self.rect
    }

    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
        self.clamp_scroll();
    }

    fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.clamp_scroll();
        self.scroll_to_selected();
    }

    fn set_selected(&mut self, index: usize) {
        self.selected = index;
        self.scroll_to_selected();
    }

    fn repaint_on_move(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let pal = &ctx.palette;
        if self.rows.is_empty() {
            return;
        }
        let (start, end) = self.visible_range();
        ctx.canvas.push_clip(self.rect);
        for index in start..end {
            let top = self.rect.top + index as f32 * self.row_height - self.scroll;
            let row_rect = Rect::new(
                self.rect.left,
                top,
                self.list_rect().right,
                top + self.row_height,
            );
            let row = &self.rows[index];
            if row.current {
                ctx.canvas.fill_rect(row_rect, pal.row_selected);
                ctx.canvas.fill_rect(
                    Rect::new(row_rect.left, row_rect.top, row_rect.left + 3.0, row_rect.bottom),
                    pal.accent,
                );
            } else if state.pressed && self.press_row == Some(index) {
                ctx.canvas.fill_rect(row_rect, pal.row_pressed);
            } else if state.hovered && self.hover_row == Some(index) {
                ctx.canvas.fill_rect(row_rect, pal.row_hover);
            }
            let title_color = if row.disabled {
                pal.text_disabled
            } else {
                pal.text
            };
            if row.subtitle.is_empty() {
                ctx.painter.text(
                    &mut *ctx.canvas,
                    Rect::new(
                        row_rect.left + 12.0,
                        row_rect.top,
                        row_rect.right - 12.0,
                        row_rect.bottom,
                    ),
                    &row.title,
                    ctx.painter.body(),
                    TextAlign::Left,
                    title_color,
                );
            } else {
                ctx.painter.text(
                    &mut *ctx.canvas,
                    Rect::new(
                        row_rect.left + 12.0,
                        row_rect.top + 3.0,
                        row_rect.right - 12.0,
                        row_rect.top + 24.0,
                    ),
                    &row.title,
                    ctx.painter.body(),
                    TextAlign::Left,
                    title_color,
                );
                ctx.painter.text(
                    &mut *ctx.canvas,
                    Rect::new(
                        row_rect.left + 12.0,
                        row_rect.top + 24.0,
                        row_rect.right - 12.0,
                        row_rect.bottom - 2.0,
                    ),
                    &row.subtitle,
                    ctx.painter.small(),
                    TextAlign::Left,
                    pal.muted,
                );
            }
            if !row.trailing.is_empty() {
                ctx.painter.text(
                    &mut *ctx.canvas,
                    Rect::new(
                        row_rect.right - 90.0,
                        row_rect.top,
                        row_rect.right - 12.0,
                        row_rect.bottom,
                    ),
                    &row.trailing,
                    ctx.painter.small(),
                    TextAlign::Right,
                    pal.muted,
                );
            }
        }
        ctx.canvas.pop_clip();

        if self.has_scrollbar() {
            ctx.canvas.fill_rect(self.scrollbar_rect(), pal.scroll_track);
            if let Some(thumb) = self.thumb_rect() {
                let color = if self.scroll_drag.is_some() {
                    pal.scroll_thumb_hover
                } else {
                    pal.scroll_thumb
                };
                ctx.canvas.fill_rect(thumb, color);
            }
        }
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        match input {
            WidgetInput::HoverAt(pos) => {
                self.hover_row = self.row_at(pos);
                None
            }
            WidgetInput::HoverLeave => {
                self.hover_row = None;
                None
            }
            WidgetInput::PressAt(pos) => {
                if let Some(thumb) = self.thumb_rect()
                    && thumb.contains_point(pos)
                {
                    self.scroll_drag = Some(pos.y - thumb.top);
                    return None;
                }
                if self.has_scrollbar() && self.scrollbar_rect().contains_point(pos) {
                    if let Some(thumb) = self.thumb_rect() {
                        let track = self.scrollbar_rect();
                        let range = (track.height() - thumb.height()).max(1.0);
                        let t = ((pos.y - thumb.height() * 0.5 - track.top) / range)
                            .clamp(0.0, 1.0);
                        self.scroll = t * self.max_scroll();
                        self.scroll_drag = Some(thumb.height() * 0.5);
                    }
                    return None;
                }
                self.press_row = self.row_at(pos);
                None
            }
            WidgetInput::DragTo(pos) => {
                if let Some(offset) = self.scroll_drag {
                    self.drag_thumb(pos, offset);
                }
                None
            }
            WidgetInput::ReleaseAt(pos) => {
                if self.scroll_drag.take().is_some() {
                    return None;
                }
                let pressed = self.press_row.take();
                let hit = self.row_at(pos);
                if let (Some(pressed), Some(hit)) = (pressed, hit)
                    && pressed == hit
                    && !self.rows.get(hit).map(|row| row.disabled).unwrap_or(true)
                {
                    return self.on_activate.as_ref().map(|handler| handler(hit));
                }
                None
            }
            WidgetInput::Wheel(delta) => {
                if self.max_scroll() <= 0.0 {
                    return None;
                }
                self.scroll -= delta * self.row_height * 3.0;
                self.clamp_scroll();
                None
            }
            WidgetInput::Key(key) => {
                use crate::event::KeyCode;
                match key.code {
                    KeyCode::Up => {
                        self.selected = self.selected.saturating_sub(1);
                        self.scroll_to_selected();
                    }
                    KeyCode::Down => {
                        self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1));
                        self.scroll_to_selected();
                    }
                    KeyCode::Enter if !self.rows.is_empty() => {
                        let index = self.selected.min(self.rows.len() - 1);
                        return self.on_activate.as_ref().map(|handler| handler(index));
                    }
                    _ => {}
                }
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(rows: usize) -> ListView<()> {
        let mut view = ListView::new("test").row_height(40.0);
        view.set_rect(Rect::from_xywh(0.0, 0.0, 200.0, 400.0));
        view.set_rows((0..rows).map(|i| Row::new(format!("row {i}"))).collect());
        view
    }

    #[test]
    fn visible_range_covers_the_viewport() {
        let view = view(1000);
        let (start, end) = view.visible_range();
        assert_eq!(start, 0);
        assert!(end >= 11 && end <= 12);
    }

    #[test]
    fn wheel_scrolls_and_clamps() {
        let mut view = view(1000);
        view.input(WidgetInput::Wheel(-10.0));
        assert!(view.scroll > 0.0);
        view.input(WidgetInput::Wheel(-10000.0));
        assert!((view.scroll - view.max_scroll()).abs() < 0.01);
    }

    #[test]
    fn row_hit_testing_accounts_for_scroll() {
        let mut view = view(1000);
        view.input(WidgetInput::Wheel(-2.0));
        let row = view.scroll / view.row_height;
        let hit = view.row_at(Point::new(10.0, view.rect.top + 5.0));
        assert_eq!(hit, Some(row as usize));
    }

    #[test]
    fn selecting_a_row_scrolls_it_into_view() {
        let mut view = view(1000);
        view.set_selected(500);
        assert!(view.scroll > 0.0);
        let top = 500.0 * view.row_height;
        assert!(view.scroll <= top);
        assert!(view.scroll + view.rect.height() >= top + view.row_height);
    }
}
