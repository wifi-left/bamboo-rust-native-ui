// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Platform backends.

#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub use window::{Cursor, WindowBuilder, WindowHandle};
