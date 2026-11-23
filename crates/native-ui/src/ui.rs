// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Retained widget container.
//!
//! `Ui` owns hit-testing, hover/press/focus state and invalidation. Widgets are
//! created once per page rebuild; state changes update values in place and only
//! the affected rectangles are invalidated.

use crate::backend::Canvas;
use crate::event::{KeyCode, KeyEvent};
use crate::geometry::{Point, Rect};
use crate::host::PaintCtx;
use crate::layout::VStack;
use crate::platform::WindowHandle;
use crate::widget::{Row, Widget, WidgetId, WidgetInput, WidgetPaint, WidgetState};

/// Anything that can accept dirty rectangles. `WindowHandle` implements this;
/// unit tests use a recording sink to assert invalidation counts.
pub trait Invalidator {
    fn invalidate(&mut self, rect: Rect);
}

#[cfg(windows)]
impl Invalidator for WindowHandle<'_> {
    fn invalidate(&mut self, rect: Rect) {
        WindowHandle::invalidate(self, rect);
    }
}

pub struct Ui<M> {
    widgets: Vec<Box<dyn Widget<M>>>,
    hover: Option<usize>,
    press: Option<usize>,
    focus: Option<usize>,
    adjusting: bool,
    messages: Vec<M>,
}

impl<M> Default for Ui<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M> Ui<M> {
    pub fn new() -> Self {
        Self {
            widgets: Vec::new(),
            hover: None,
            press: None,
            focus: None,
            adjusting: false,
            messages: Vec::new(),
        }
    }

    /// Drop every widget; call on page switch / rebuild, then invalidate all.
    pub fn clear(&mut self) {
        self.widgets.clear();
        self.hover = None;
        self.press = None;
        self.focus = None;
        self.adjusting = false;
    }

    pub fn add(&mut self, widget: impl Widget<M> + 'static) -> &mut Self {
        self.widgets.push(Box::new(widget));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.widgets.is_empty()
    }

    pub fn len(&self) -> usize {
        self.widgets.len()
    }

    fn index_of(&self, id: WidgetId) -> Option<usize> {
        self.widgets.iter().position(|widget| widget.id() == id)
    }

    /// Stack widgets vertically in insertion order using their preferred
    /// heights. Only called on layout changes.
    pub fn layout_vertical(&mut self, area: Rect, gap: f32) {
        let mut stack = VStack::new(area, gap);
        for widget in &mut self.widgets {
            let height = widget.preferred_height(area.width());
            widget.set_rect(stack.next(height));
        }
    }

    pub fn set_rect(&mut self, id: WidgetId, rect: Rect) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_rect(rect);
        }
    }

    pub fn rect(&self, id: WidgetId) -> Option<Rect> {
        self.widgets
            .iter()
            .find(|widget| widget.id() == id)
            .map(|widget| widget.rect())
    }

    pub fn set_enabled(&mut self, id: WidgetId, enabled: bool) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_enabled(enabled);
        }
    }

    pub fn set_value(&mut self, id: WidgetId, value: f32) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_value(value);
        }
    }

    pub fn set_toggle(&mut self, id: WidgetId, on: bool) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_toggle(on);
        }
    }

    pub fn set_selected(&mut self, id: WidgetId, selected: usize) {
        if let Some(slot) = self.index_of(id) {
            self.widgets[slot].set_selected(selected);
        }
    }

    pub fn set_rows(&mut self, id: WidgetId, rows: Vec<Row>) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_rows(rows);
        }
    }

    pub fn set_label(&mut self, id: WidgetId, label: impl Into<String>) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_label(label.into());
        }
    }

    pub fn set_progress(&mut self, id: WidgetId, value: f32) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_progress(value);
        }
    }

    pub fn set_visible(&mut self, id: WidgetId, visible: bool) {
        if let Some(index) = self.index_of(id) {
            self.widgets[index].set_visible(visible);
        }
    }

    pub fn hover_id(&self) -> Option<WidgetId> {
        self.hover.map(|index| self.widgets[index].id())
    }

    pub fn set_message(&mut self, id: WidgetId, text: impl Into<String>, error: bool) {
        if let Some(slot) = self.index_of(id) {
            self.widgets[slot].set_message(text.into(), error);
        }
    }

    pub fn focus_id(&self) -> Option<WidgetId> {
        self.focus.map(|index| self.widgets[index].id())
    }

    pub fn adjusting(&self) -> bool {
        self.adjusting
    }

    pub fn set_focus(&mut self, id: WidgetId, sink: &mut impl Invalidator) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        self.focus_on(Some(index), sink);
        true
    }

    /// Drain application messages produced since the last call.
    pub fn drain_messages(&mut self) -> Vec<M> {
        std::mem::take(&mut self.messages)
    }

    pub fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let palette = *ctx.painter.palette();
        for index in 0..self.widgets.len() {
            let rect = self.widgets[index].rect();
            if rect.is_empty() || !ctx.hits(rect) {
                continue;
            }
            let state = WidgetState {
                hovered: self.hover == Some(index),
                pressed: self.press == Some(index),
                focused: self.focus == Some(index),
                adjusting: self.adjusting && self.focus == Some(index),
                enabled: self.widgets[index].enabled(),
            };
            let mut paint = WidgetPaint {
                painter: ctx.painter,
                canvas: &mut *ctx.canvas,
                palette,
            };
            self.widgets[index].paint(&mut paint, &state);
        }
        if let Some(index) = self.focus {
            let rect = self.widgets[index].rect();
            if !rect.is_empty() && ctx.hits(rect) {
                let width = if self.adjusting { 2.0 } else { 1.0 };
                let inset = if self.adjusting {
                    1.0
                } else {
                    self.widgets[index].focus_inset()
                };
                outline(&mut *ctx.canvas, rect.inset(inset, inset), palette.accent, width);
            }
        }
    }

    pub fn pointer_move(&mut self, pos: Point, sink: &mut impl Invalidator) -> bool {
        let hit = self.hit_index(pos);
        let mut changed = false;
        if hit != self.hover {
            if let Some(old) = self.hover {
                sink.invalidate(self.widgets[old].rect());
                let _ = self.widgets[old].input(WidgetInput::HoverLeave);
            }
            self.hover = hit;
            if let Some(new) = hit {
                sink.invalidate(self.widgets[new].rect());
                let _ = self.widgets[new].input(WidgetInput::HoverEnter);
            }
            changed = true;
        }
        if let Some(index) = self.press {
            self.dispatch(index, WidgetInput::DragTo(pos), sink);
        }
        if let Some(index) = hit {
            self.dispatch(index, WidgetInput::HoverAt(pos), sink);
        }
        changed
    }

    pub fn pointer_down(&mut self, pos: Point, sink: &mut impl Invalidator) -> bool {
        let hit = self.hit_index(pos);
        if hit != self.hover {
            if let Some(old) = self.hover {
                sink.invalidate(self.widgets[old].rect());
            }
            self.hover = hit;
        }
        self.press = hit;
        let Some(index) = hit else {
            return false;
        };
        sink.invalidate(self.widgets[index].rect());
        if self.widgets[index].focusable() {
            self.focus_on(Some(index), sink);
        }
        self.dispatch(index, WidgetInput::PressAt(pos), sink);
        true
    }

    pub fn pointer_up(&mut self, pos: Point, sink: &mut impl Invalidator) -> bool {
        let Some(index) = self.press.take() else {
            return false;
        };
        let hit = self.hit_index(pos);
        sink.invalidate(self.widgets[index].rect());
        self.dispatch(index, WidgetInput::ReleaseAt(pos), sink);
        if hit == Some(index) {
            self.dispatch(index, WidgetInput::ClickAt(pos), sink);
        }
        true
    }

    pub fn pointer_leave(&mut self, sink: &mut impl Invalidator) {
        if let Some(index) = self.hover.take() {
            sink.invalidate(self.widgets[index].rect());
            let _ = self.widgets[index].input(WidgetInput::HoverLeave);
        }
    }

    pub fn wheel(&mut self, pos: Point, delta: f32, sink: &mut impl Invalidator) -> bool {
        let Some(index) = self.hit_index(pos) else {
            return false;
        };
        self.dispatch(index, WidgetInput::Wheel(delta), sink);
        true
    }

    /// Handle navigation and activation. Returns false when the key is not
    /// consumed, so the host can apply global shortcuts.
    pub fn key(&mut self, key: KeyEvent, sink: &mut impl Invalidator) -> bool {
        match key.code {
            KeyCode::Tab => {
                self.move_focus(if key.shift { -1 } else { 1 }, sink);
                true
            }
            KeyCode::Up => {
                if self.adjusting {
                    self.step(1, sink);
                } else {
                    self.move_focus(-1, sink);
                }
                true
            }
            KeyCode::Down => {
                if self.adjusting {
                    self.step(-1, sink);
                } else {
                    self.move_focus(1, sink);
                }
                true
            }
            KeyCode::Left => {
                if self.adjusting {
                    self.step(-1, sink);
                } else {
                    self.move_focus(-1, sink);
                }
                true
            }
            KeyCode::Right => {
                if self.adjusting {
                    self.step(1, sink);
                } else {
                    self.move_focus(1, sink);
                }
                true
            }
            KeyCode::Enter | KeyCode::Space => {
                let Some(index) = self.focus else {
                    return false;
                };
                if self.adjusting {
                    return true;
                }
                if self.widgets[index].adjustable() {
                    self.adjusting = true;
                    sink.invalidate(self.widgets[index].rect());
                } else {
                    self.dispatch(index, WidgetInput::Activate, sink);
                    sink.invalidate(self.widgets[index].rect());
                }
                true
            }
            KeyCode::Escape => {
                if self.adjusting {
                    self.adjusting = false;
                    if let Some(index) = self.focus {
                        sink.invalidate(self.widgets[index].rect());
                    }
                    true
                } else {
                    false
                }
            }
            _ => {
                if self.adjusting && let Some(index) = self.focus {
                    self.dispatch(index, WidgetInput::Key(key), sink);
                    return true;
                }
                false
            }
        }
    }

    fn step(&mut self, direction: i32, sink: &mut impl Invalidator) {
        if let Some(index) = self.focus {
            self.dispatch(index, WidgetInput::Step(direction), sink);
        }
    }

    fn dispatch(&mut self, index: usize, input: WidgetInput, sink: &mut impl Invalidator) {
        let repaint = match input {
            WidgetInput::HoverAt(_) | WidgetInput::DragTo(_) | WidgetInput::Key(_) => {
                self.widgets[index].repaint_on_move()
            }
            _ => true,
        };
        let message = self.widgets[index].input(input);
        if repaint {
            sink.invalidate(self.widgets[index].rect());
        }
        if let Some(message) = message {
            self.messages.push(message);
        }
    }

    fn hit_index(&self, pos: Point) -> Option<usize> {
        for (index, widget) in self.widgets.iter().enumerate().rev() {
            if widget.enabled() && widget.rect().contains_point(pos) {
                return Some(index);
            }
        }
        None
    }

    fn focus_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = self
            .widgets
            .iter()
            .enumerate()
            .filter(|(_, widget)| widget.focusable() && widget.enabled() && !widget.rect().is_empty())
            .map(|(index, _)| index)
            .collect();
        order.sort_by(|a, b| {
            let ra = self.widgets[*a].rect();
            let rb = self.widgets[*b].rect();
            ra.top
                .total_cmp(&rb.top)
                .then_with(|| ra.left.total_cmp(&rb.left))
        });
        order
    }

    fn move_focus(&mut self, delta: i32, sink: &mut impl Invalidator) {
        let order = self.focus_order();
        if order.is_empty() {
            return;
        }
        let position = self
            .focus
            .and_then(|index| order.iter().position(|candidate| *candidate == index));
        let next = match position {
            Some(position) => {
                let len = order.len() as i32;
                ((position as i32 + delta).rem_euclid(len)) as usize
            }
            None => {
                if delta < 0 {
                    order.len() - 1
                } else {
                    0
                }
            }
        };
        self.focus_on(Some(order[next]), sink);
    }

    fn focus_on(&mut self, index: Option<usize>, sink: &mut impl Invalidator) {
        if self.focus == index {
            return;
        }
        if let Some(old) = self.focus {
            sink.invalidate(self.widgets[old].rect());
        }
        self.focus = index;
        self.adjusting = false;
        if let Some(new) = index {
            sink.invalidate(self.widgets[new].rect());
        }
    }
}

fn outline(canvas: &mut dyn Canvas, rect: Rect, color: crate::Color, width: f32) {
    if rect.is_empty() {
        return;
    }
    canvas.fill_rect(
        Rect::new(rect.left, rect.top, rect.right, rect.top + width),
        color,
    );
    canvas.fill_rect(
        Rect::new(rect.left, rect.bottom - width, rect.right, rect.bottom),
        color,
    );
    canvas.fill_rect(
        Rect::new(rect.left, rect.top, rect.left + width, rect.bottom),
        color,
    );
    canvas.fill_rect(
        Rect::new(rect.right - width, rect.top, rect.right, rect.bottom),
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{Button, Slider};

    #[derive(Default)]
    struct Sink {
        rects: Vec<Rect>,
    }

    impl Sink {
        fn take(&mut self) -> Vec<Rect> {
            std::mem::take(&mut self.rects)
        }
    }

    impl Invalidator for Sink {
        fn invalidate(&mut self, rect: Rect) {
            self.rects.push(rect);
        }
    }

    fn two_buttons() -> (Ui<u32>, Rect, Rect) {
        let a = Rect::from_xywh(0.0, 0.0, 100.0, 36.0);
        let b = Rect::from_xywh(0.0, 50.0, 100.0, 86.0);
        let mut ui: Ui<u32> = Ui::new();
        ui.add(Button::new("a", "A", 1u32));
        ui.add(Button::new("b", "B", 2u32));
        ui.set_rect(WidgetId::new("a"), a);
        ui.set_rect(WidgetId::new("b"), b);
        (ui, a, b)
    }

    #[test]
    fn hover_change_invalidates_exactly_two_rects() {
        let (mut ui, a, b) = two_buttons();
        let mut sink = Sink::default();
        assert!(ui.pointer_move(Point::new(10.0, 10.0), &mut sink));
        assert_eq!(sink.take(), vec![a]);
        // Moving inside the same widget repaints nothing.
        ui.pointer_move(Point::new(20.0, 15.0), &mut sink);
        assert!(sink.take().is_empty());
        // Entering another widget repaints the one left and the one entered.
        ui.pointer_move(Point::new(10.0, 60.0), &mut sink);
        let rects = sink.take();
        assert_eq!(rects.len(), 2);
        assert!(rects.contains(&a));
        assert!(rects.contains(&b));
    }

    #[test]
    fn click_emits_one_message() {
        let (mut ui, _, _) = two_buttons();
        let mut sink = Sink::default();
        ui.pointer_down(Point::new(10.0, 10.0), &mut sink);
        ui.pointer_up(Point::new(10.0, 10.0), &mut sink);
        assert_eq!(ui.drain_messages(), vec![1]);
        assert!(ui.drain_messages().is_empty());
    }

    #[test]
    fn tab_focuses_the_first_widget_and_enter_activates() {
        let (mut ui, a, _) = two_buttons();
        let mut sink = Sink::default();
        let tab = KeyEvent {
            code: KeyCode::Tab,
            vk: 0x09,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
        };
        assert!(ui.key(tab, &mut sink));
        assert_eq!(ui.focus_id(), Some(WidgetId::new("a")));
        assert!(sink.take().contains(&a));
        let enter = KeyEvent {
            code: KeyCode::Enter,
            vk: 0x0D,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
        };
        assert!(ui.key(enter, &mut sink));
        assert_eq!(ui.drain_messages(), vec![1]);
    }

    #[test]
    fn escape_leaves_adjust_mode_without_a_message() {
        let mut ui: Ui<u32> = Ui::new();
        ui.add(Slider::new("s", 0.5, 0.0..=1.0, |value| value.to_bits()));
        ui.set_rect(WidgetId::new("s"), Rect::from_xywh(0.0, 0.0, 200.0, 32.0));
        let mut sink = Sink::default();
        ui.set_focus(WidgetId::new("s"), &mut sink);
        let key = |code| KeyEvent {
            code,
            vk: 0,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
        };
        assert!(ui.key(key(KeyCode::Enter), &mut sink));
        assert!(ui.adjusting());
        ui.key(key(KeyCode::Escape), &mut sink);
        assert!(!ui.adjusting());
        assert!(ui.drain_messages().is_empty());
    }

    #[test]
    fn add_and_state_setters_dispatch_by_id() {
        let mut ui: Ui<u32> = Ui::new();
        ui.add(Button::new("btn", "Go", 1u32));
        ui.set_value(WidgetId::new("btn"), 0.5);
        ui.set_rows(WidgetId::new("btn"), Vec::new());
        assert!(ui.len() == 1);
        assert!(ui.focus_id().is_none());
    }

    #[test]
    fn vertical_layout_stacks_widgets() {
        let mut ui: Ui<u32> = Ui::new();
        ui.add(Button::new("a", "A", 1u32));
        ui.add(Button::new("b", "B", 2u32));
        ui.layout_vertical(Rect::new(0.0, 0.0, 300.0, 200.0), 8.0);
        let a = ui.rect(WidgetId::new("a")).unwrap();
        let b = ui.rect(WidgetId::new("b")).unwrap();
        assert_eq!(a.top, 0.0);
        assert_eq!(b.top, a.bottom + 8.0);
    }

    #[test]
    fn drain_messages_is_empty_without_input() {
        let mut ui: Ui<u32> = Ui::new();
        ui.add(Button::new("btn", "Go", 1u32));
        assert!(ui.drain_messages().is_empty());
    }
}
