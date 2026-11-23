//! Platform backends.

#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub use window::{Cursor, WindowBuilder, WindowHandle};
