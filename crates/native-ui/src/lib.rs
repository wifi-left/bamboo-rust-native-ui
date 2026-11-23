// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Bamboo Native UI — a small, declarative native Windows UI framework.
//!
//! Design contract (see `docs/DECISIONS.md`):
//!
//! - The application computes widget rectangles; the framework only paints the
//!   dirty rectangles and routes normalized events. State changes never trigger
//!   a relayout or a full-window repaint.
//! - Public types are platform-neutral. The GDI backend lives behind
//!   `#[cfg(windows)]` and is the only place that touches Win32.
//! - One persistent back buffer per window; only the dirty bounding box is
//!   blitted. Idle means zero paints.
//! - Paint-path allocations are forbidden: dirty rectangles are borrowed, text
//!   is borrowed, caches live in the backend for the lifetime of the window.

pub mod backend;
pub mod color;
pub mod event;
pub mod geometry;
pub mod layout;
pub mod painter;
pub mod theme;
pub mod ui;
pub mod widget;
pub mod widgets;

#[cfg(windows)]
pub mod host;
#[cfg(windows)]
pub mod platform;

#[cfg(windows)]
pub mod diagnostics;

pub use backend::{Canvas, FontFace, FontWeight, ImageData, ImageId, TextAlign, TextStyle};
pub use color::Color;
pub use event::{Event, KeyCode, KeyEvent, MouseButton};
pub use geometry::{Insets, Point, Rect, Size};
pub use painter::Painter;
pub use theme::{ACCENT_NAMES, ACCENT_PRESETS, ListDensity, Palette, ThemeSettings};
pub use ui::{Invalidator, Ui};
pub use widget::{Row, Widget, WidgetId, WidgetInput, WidgetPaint, WidgetState};

#[cfg(windows)]
pub use host::{Host, PaintCtx};
#[cfg(windows)]
pub use platform::{Cursor, WindowBuilder, WindowHandle};
