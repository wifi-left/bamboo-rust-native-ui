// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Platform backends.
//!
//! `windows/` and `linux/` implement the same public surface. The target is
//! selected here; `lib.rs` re-exports `WindowBuilder`, `WindowHandle` and
//! [`RunResult`].

#[cfg(any(windows, test))]
mod edit_clip;

#[cfg(windows)]
mod windows;

#[cfg(all(target_os = "linux", feature = "wayland"))]
mod wayland;

// X11 is also the no-default-features fallback. Cargo cannot condition a
// dependency on the absence of a feature, so the Wayland build sees x11rb
// in the Linux manifest even though it never opens an X11 connection.
#[cfg(all(target_os = "linux", feature = "wayland"))]
use x11rb as _;

#[cfg(all(target_os = "linux", not(feature = "wayland")))]
mod linux;

#[cfg(target_os = "linux")]
mod menu_view;

// Display-independent Linux services (D-Bus notifications/tray/AT-SPI and the
// portal + themed dialogs), compiled by both the X11 and Wayland hosts.
#[cfg(target_os = "linux")]
pub(crate) mod linux_common;

#[cfg(windows)]
pub use windows::{EventLoop, WHEEL_PAGE_LINES, WindowBuilder, WindowHandle, WindowWaker, wheel_lines};

#[cfg(all(target_os = "linux", feature = "wayland"))]
pub use wayland::{WHEEL_PAGE_LINES, WindowBuilder, WindowHandle, wheel_lines};

#[cfg(all(target_os = "linux", not(feature = "wayland")))]
pub use linux::{WHEEL_PAGE_LINES, WindowBuilder, WindowHandle, wheel_lines};

#[cfg(windows)]
pub use windows::keyboard;

/// Result type of [`WindowBuilder::run`](crate::WindowBuilder::run). On
/// Windows it is `windows::core::Result`; Linux uses `std::io::Result`.
#[cfg(windows)]
pub type RunResult<T> = windows_core::Result<T>;

#[cfg(target_os = "linux")]
pub type RunResult<T> = std::io::Result<T>;

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("bamboo-native-ui currently supports Windows and Linux/X11");
