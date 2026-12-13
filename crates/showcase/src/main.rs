// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Bamboo Native UI showcase.
//!
//! The full catalog is the Windows application in `native.rs`. Linux builds a
//! small smoke page (`linux.rs`) that exercises the same container, widgets,
//! software canvas and X11 host; the full catalog is Windows-only until the
//! remaining native features (menus, dialogs, UIA) exist there too.

#[cfg(windows)]
mod catalog;
#[cfg(all(windows, feature = "m7"))]
mod meter;
#[cfg(windows)]
mod uia_probe;

#[cfg(windows)]
mod native;
#[cfg(not(windows))]
mod linux;

// P5k: the hidden `--wayland-inject` test tool (headless Wayland smoke).
#[cfg(all(target_os = "linux", feature = "wayland"))]
mod inject;

fn main() -> std::process::ExitCode {
    #[cfg(all(target_os = "linux", feature = "wayland"))]
    if std::env::args().any(|arg| arg == "--wayland-inject") {
        return match inject::run() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("wayland-inject: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    #[cfg(windows)]
    {
        native::run()
    }
    #[cfg(not(windows))]
    {
        linux::run()
    }
}
