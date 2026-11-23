//! Platform backends.

#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub use window::{WindowBuilder, WindowHandle};
