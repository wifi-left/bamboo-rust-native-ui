// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Win32 platform layer.

pub mod window;

pub mod keyboard;

pub(crate) mod uia;

pub(crate) mod dialog;

pub(crate) mod color_window;

pub(crate) mod menu;

pub(crate) mod dark_theme;

pub(crate) mod drag_drop;

pub(crate) mod notification;

pub(crate) mod tooltip;

pub use window::{WindowBuilder, WindowHandle};

/// Lines a wheel notch scrolls, from the system setting
/// (`SPI_GETWHEELSCROLLLINES`, 3 by default). The "scroll a page" choice is
/// reported as [`WHEEL_PAGE_LINES`] and a failed query falls back to 3.
pub fn wheel_lines() -> f32 {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut lines: u32 = 3;
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some(&mut lines as *mut u32 as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if result.is_err() || lines == 0 {
        return 3.0;
    }
    // WHEEL_PAGESCROLL (MAXDWORD) asks for a page per notch; the scrollable
    // widgets turn the marker into "the whole range".
    if lines >= WHEEL_PAGE_LINES as u32 {
        WHEEL_PAGE_LINES
    } else {
        lines as f32
    }
}

/// Marker for "a notch scrolls a page" in [`wheel_lines`].
pub const WHEEL_PAGE_LINES: f32 = 100.0;

/// The raw `raw-window-handle` pair for this HWND. Used by `CustomBackend`;
/// the handles are copied out so a backend does not borrow the window.
#[cfg(feature = "custom-backend")]
pub(crate) fn raw_handles(
    hwnd: windows::Win32::Foundation::HWND,
    instance: windows::Win32::Foundation::HINSTANCE,
) -> Option<(
    raw_window_handle::RawWindowHandle,
    raw_window_handle::RawDisplayHandle,
)> {
    use std::num::NonZeroIsize;

    use raw_window_handle::{
        RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
    };

    let hwnd = NonZeroIsize::new(hwnd.0 as isize)?;
    let mut handle = Win32WindowHandle::new(hwnd);
    handle.hinstance = NonZeroIsize::new(instance.0 as isize);
    Some((
        RawWindowHandle::Win32(handle),
        RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
    ))
}
