// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Public seam for application-provided GPU/Vulkan presenters (P2).
//!
//! The framework keeps its built-in canvases (GDI/D2D on Windows,
//! `SoftwareCanvas` on Linux). An application that wants a GPU path implements
//! [`CustomBackend`] and installs it with
//! [`WindowBuilder::custom_backend`](crate::WindowBuilder::custom_backend).
//! This is deliberately the only GPU integration point: the crate never depends
//! on wgpu, ash or a Vulkan loader.
//!
//! Two modes:
//! - **Presenter only** (the default [`CustomBackend::create_canvas`] returns
//!   `None`): the built-in canvas paints the readable BGRA back buffer and
//!   [`CustomBackend::present`] uploads/presents it. Text, anti-aliasing and
//!   every widget stay exactly as the built-in backend draws them.
//! - **Custom canvas** (`create_canvas` returns `Some`): the returned
//!   [`Canvas`] draws the frame itself (GPU geometry/text); the framework still
//!   provides the same `SurfaceInfo`, DPI and dirty rectangles. The custom
//!   canvas owns its own text and glyph handling.
//!
//! A `present` that returns `false` makes the window fall back to the built-in
//! backend on the next frame and drops the custom backend.

use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use crate::backend::{BufferInfo, Canvas};
use crate::geometry::{PxRect, Size};

/// The native surface and the geometry of the current frame.
///
/// Handles are the raw `raw-window-handle` 0.6 values, copied out of the
/// window, so a backend can create a wgpu `Surface` or a Vulkan surface
/// without borrowing the framework.
pub struct SurfaceInfo {
    /// Native window handle (HWND on Windows, Xlib window in P3).
    pub window: RawWindowHandle,
    /// Native display handle (Win32 display, Xlib display in P3).
    pub display: RawDisplayHandle,
    /// Client size in DIPs.
    pub size_dip: Size,
    /// Client size in physical pixels.
    pub size_px: (u32, u32),
    /// Device scale (`dpi / 96`).
    pub dpi: f32,
}

/// One frame handed to [`CustomBackend::present`].
pub struct FrameInfo<'a> {
    pub surface: SurfaceInfo,
    /// Readable BGRA pixels of the back buffer (top-down, `stride` bytes per
    /// row). The framework flushed GDI/D2D before exposing it. The alpha byte
    /// is not meaningful for GDI output; treat the frame as opaque when
    /// presenting.
    pub pixels: BufferInfo<'a>,
    /// Physical dirty rectangles; upload/present only these when possible.
    pub dirty: &'a [PxRect],
}

/// An application-provided GPU/Vulkan presenter.
pub trait CustomBackend {
    /// Optionally take over drawing for this frame. Returning `Some` means the
    /// canvas draws the frame (the built-in canvas is not used); `None` uses the
    /// built-in canvas and [`Self::present`] receives the finished BGRA buffer.
    ///
    /// Called once per frame before painting, so implementations should reuse
    /// device/pipeline state across calls.
    fn create_canvas(&mut self, _surface: &SurfaceInfo) -> Option<Box<dyn Canvas>> {
        None
    }

    /// Upload and present the frame. Return `false` to fall back to the
    /// built-in presenter and drop this backend. Called after painting.
    fn present(&mut self, frame: &FrameInfo<'_>) -> bool;
}
