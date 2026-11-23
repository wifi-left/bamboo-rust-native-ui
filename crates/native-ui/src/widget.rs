// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Retained widget contract.
//!
//! Widgets are created once per page rebuild and persist until the next
//! rebuild. The [`crate::Ui`] container owns hit-testing, hover/press/focus
//! state and invalidation, so widgets only paint and translate high-level
//! input into messages.

use crate::backend::Canvas;
use crate::event::KeyEvent;
use crate::geometry::{Point, Rect};
use crate::painter::Painter;
use crate::theme::Palette;

/// Stable widget identity. Using `&'static str` keeps ids allocation-free and
/// readable in logs; the M7 XML skin maps rects by these names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WidgetId(pub &'static str);

impl WidgetId {
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }
}

/// Visual/interaction state supplied by the container at paint time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WidgetState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    /// Keyboard adjustment mode (sliders): solid focus frame.
    pub adjusting: bool,
    pub enabled: bool,
}

/// Paint context for one widget.
pub struct WidgetPaint<'a> {
    pub painter: &'a Painter,
    pub canvas: &'a mut dyn Canvas,
    pub palette: Palette,
}

impl WidgetPaint<'_> {
    pub fn enabled_color(&self, enabled: bool, normal: crate::Color, disabled: crate::Color) -> crate::Color {
        if enabled { normal } else { disabled }
    }
}

/// High-level input after the container has resolved hit-testing.
#[derive(Clone, Copy, Debug)]
pub enum WidgetInput {
    HoverEnter,
    HoverLeave,
    /// Pointer moved while hovering this widget.
    HoverAt(Point),
    PressAt(Point),
    /// Pointer moved while the button is held on this widget.
    DragTo(Point),
    ReleaseAt(Point),
    /// Press and release landed on this widget.
    ClickAt(Point),
    Wheel(f32),
    /// Keyboard step in a slider (negative decreases).
    Step(i32),
    /// Enter/Space while focused (non-adjustable widgets).
    Activate,
    Key(KeyEvent),
}

/// One virtual list row.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub title: String,
    pub subtitle: String,
    pub trailing: String,
    pub current: bool,
    pub disabled: bool,
}

impl Row {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    pub fn trailing(mut self, trailing: impl Into<String>) -> Self {
        self.trailing = trailing.into();
        self
    }

    pub fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// A retained control. `M` is the application message type.
pub trait Widget<M> {
    fn id(&self) -> WidgetId;
    fn rect(&self) -> Rect;
    fn set_rect(&mut self, rect: Rect);

    /// Height the widget wants in a vertical stack.
    fn preferred_height(&self, _width: f32) -> f32 {
        36.0
    }

    fn enabled(&self) -> bool {
        true
    }

    fn focusable(&self) -> bool {
        true
    }

    /// Enter/Space toggles keyboard adjustment instead of clicking.
    fn adjustable(&self) -> bool {
        false
    }

    /// Whether pointer motion over this widget changes its visual state
    /// (list row hover, slider drag preview). Avoids repainting on every move
    /// for ordinary buttons.
    fn repaint_on_move(&self) -> bool {
        false
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState);

    /// Translate input into a message. Returns `Some` when the application
    /// should react.
    fn input(&mut self, input: WidgetInput) -> Option<M>;

    // State updates pushed by the application when its data changes. The
    // container dispatches by id; widgets that do not use a setter ignore it.
    fn set_enabled(&mut self, _enabled: bool) {}
    fn set_value(&mut self, _value: f32) {}
    fn set_toggle(&mut self, _on: bool) {}
    fn set_selected(&mut self, _index: usize) {}
    fn set_rows(&mut self, _rows: Vec<Row>) {}
    fn set_label(&mut self, _label: String) {}
    fn set_progress(&mut self, _value: f32) {}
    fn set_visible(&mut self, _visible: bool) {}
    fn set_message(&mut self, _text: String, _error: bool) {}

    /// Focus ring extra margin (buttons look better with a tighter ring).
    fn focus_inset(&self) -> f32 {
        2.0
    }
}
