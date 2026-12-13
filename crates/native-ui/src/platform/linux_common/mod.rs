// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Display-independent Linux services shared by the X11 and Wayland hosts.
//!
//! These modules speak D-Bus (or open framework-owned windows through the
//! platform-neutral `WindowBuilder`), so both Linux hosts compile the same
//! code instead of duplicating it. X11-specific pieces (IBus key routing, the
//! X11 tooltip popup) stay in `platform/linux`.

pub(crate) mod a11y_bus;
pub(crate) mod dialog;
pub(crate) mod notifications;
pub(crate) mod status_notifier;

/// Decode `%XX` escapes in a URI path (UTF-8); invalid escapes stay literal.
pub(crate) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The local path of a `file:` URI, or `None` for another scheme.
pub(crate) fn file_uri_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file:")?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let path = if rest.starts_with('/') {
        rest
    } else {
        &rest[rest.find('/')?..]
    };
    Some(std::path::PathBuf::from(percent_decode(path)))
}
