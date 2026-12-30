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

/// Keep distant updates separate but cap fragmentation during input bursts.
pub(crate) fn invalidate(dirty: &mut Vec<crate::geometry::Rect>, rect: crate::geometry::Rect, size: crate::geometry::Size) {
    use crate::geometry::{Rect, merge_damage};
    if let Some(piece) = rect.intersect(Rect::from_size(size)) {
        merge_damage(dirty, piece, 32);
    }
}

/// poll(2) takes whole milliseconds. Truncating a positive remainder to 0
/// would spin until the next timer tick.
pub(crate) fn poll_timeout(remaining: std::time::Duration) -> i32 {
    remaining.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
}

#[test]
fn poll_sleeps_until_the_deadline() {
    use std::time::Duration;
    assert_eq!(poll_timeout(Duration::ZERO), 0);
    assert_eq!(poll_timeout(Duration::from_nanos(1)), 1);
    assert_eq!(poll_timeout(Duration::from_micros(1500)), 2);
    assert_eq!(poll_timeout(Duration::MAX), i32::MAX);
}

#[test]
fn damage_is_clipped_merged_and_bounded() {
    use crate::geometry::{Rect, Size};
    let mut dirty = Vec::new();
    let size = Size::new(500.0, 50.0);
    for _ in 0..100 {
        invalidate(&mut dirty, Rect::new(-5.0, -1.0, 9.0, 12.0), size);
    }
    assert_eq!(dirty, [Rect::new(0.0, 0.0, 9.0, 12.0)]);
    for i in 1..50 {
        invalidate(&mut dirty, Rect::from_xywh(i as f32 * 10.0, 5.0, 2.0, 2.0), size);
    }
    assert!(dirty.len() <= 32);
}
