// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! The native EDIT window is inset from the logical field. Its region uses
//! child-local pixels, while forwarded padding clicks use client DIPs.

use crate::geometry::{Point, PxRect, Rect};

pub(super) fn hit(field: Rect, clip: Option<Rect>, pos: Point) -> bool {
    field.contains_point(pos) && clip.is_none_or(|rect| rect.contains_point(pos))
}

/// No region for a fully visible child. An empty region keeps the HWND alive
/// and focused without exposing it outside the viewport.
pub(super) fn region(child: Rect, clip: Option<Rect>, scale: f32) -> Option<PxRect> {
    let clip = clip?;
    let bounds = child.to_px(scale);
    let Some(visible) = child.intersect(clip) else {
        return Some(PxRect::default());
    };
    let visible = visible.to_px(scale);
    (visible != bounds).then_some(PxRect {
        left: visible.left - bounds.left,
        top: visible.top - bounds.top,
        right: visible.right - bounds.left,
        bottom: visible.bottom - bounds.top,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_out_and_back_at_fractional_dpi() {
        let child = Rect::new(10.0, 10.0, 110.0, 30.0);
        let strip = Rect::new(20.0, 16.0, 120.0, 40.0);
        let partial = Some(PxRect {
            left: 13,
            top: 8,
            right: 126,
            bottom: 26,
        });
        assert_eq!(region(child, Some(strip), 1.25), partial);
        assert_eq!(
            region(child, Some(Rect::default()), 1.25),
            Some(PxRect::default())
        );
        assert_eq!(region(child, Some(strip), 1.25), partial);
        assert_eq!(region(child, Some(child), 1.25), None);
        assert_eq!(region(child, None, 1.25), None);
    }

    #[test]
    fn only_visible_padding_forwards_clicks() {
        let field = Rect::new(0.0, 0.0, 120.0, 40.0);
        let child = field.inset(1.0, 10.0);
        let padding = Rect::new(0.0, 32.0, 120.0, 40.0);
        assert_eq!(region(child, Some(padding), 1.0), Some(PxRect::default()));
        let pos = Point::new(20.0, 34.0);
        assert!(hit(field, Some(padding), pos));
        assert!(!hit(field, Some(padding), child.center()));
        assert!(!hit(field, Some(Rect::default()), pos));
        assert!(hit(field, None, child.center()));
    }
}
