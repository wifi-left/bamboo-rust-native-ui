// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Window host contract.
//!
//! The application implements [`Host`] and never sees `WM_*` messages. The
//! host returns normalized events; painting receives a borrowed dirty-rect
//! list and must only draw intersecting widgets.

use crate::backend::Canvas;
use crate::event::Event;
use crate::geometry::{Rect, Size};
use crate::painter::Painter;
use crate::platform::WindowHandle;

/// One paint pass.
pub struct PaintCtx<'a> {
    pub painter: &'a Painter,
    pub canvas: &'a mut dyn Canvas,
    /// Merged dirty rectangles in DIPs. Draw only widgets that intersect them.
    pub dirty: &'a [Rect],
    pub size: Size,
    pub dpi: f32,
}

impl PaintCtx<'_> {
    pub fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    /// Whether `rect` intersects any dirty rectangle.
    pub fn hits(&self, rect: Rect) -> bool {
        self.dirty.iter().any(|dirty| dirty.intersects(rect))
    }

    pub fn full(&self) -> Rect {
        Rect::from_size(self.size)
    }
}

/// The application side of a window.
pub trait Host {
    /// Draw. Only widgets intersecting `ctx.dirty` need to be painted.
    fn paint(&mut self, ctx: &mut PaintCtx<'_>);

    /// Handle one normalized event. Return `true` when consumed.
    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        let _ = (event, window);
        false
    }

    /// Animation / heartbeat tick (installed by `set_animation_timer`).
    fn timer(&mut self, window: &mut WindowHandle<'_>) {
        let _ = window;
    }

    /// Client size changed (DIPs). Recompute layout and invalidate everything
    /// once; this is the only place layout may be recomputed.
    fn resize(&mut self, size: Size, dpi: f32, window: &mut WindowHandle<'_>) {
        let _ = (size, dpi, window);
    }

    /// DPI changed. Font caches are already dropped by the framework.
    fn dpi_changed(&mut self, dpi: f32, window: &mut WindowHandle<'_>) {
        let _ = (dpi, window);
    }

    /// The window is created and visible. Install timers, request initial
    /// focus, and invalidate once if needed.
    fn started(&mut self, window: &mut WindowHandle<'_>) {
        let _ = window;
    }

    /// `WM_CLOSE`: return false to veto closing (e.g. hide to tray instead).
    fn close(&mut self) -> bool {
        true
    }

    /// The window is being destroyed; release resources.
    fn destroy(&mut self) {}
}
