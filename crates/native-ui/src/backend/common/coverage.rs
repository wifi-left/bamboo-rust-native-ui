// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Portable anti-aliased coverage maps.
//!
//! The geometry is pure math: a shape predicate is rasterized with a convex
//! fast path and `samples × samples` supersampling on edge pixels. Both
//! backends share it: GDI caches the maps, the Linux software canvas blends
//! them directly.

/// Geometry (no color) of a coverage map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CoverageShape {
    /// Rounded rectangle with `[top-left, top-right, bottom-right, bottom-left]`
    /// radii in pixels.
    Corners([i32; 4]),
    /// A rounded outline: uniformly rounded rect minus its inset.
    Ring { radius: i32, thickness: i32 },
    /// A rounded outline with independent corner radii.
    RingCorners { corners: [i32; 4], thickness: i32 },
    /// A rounded rectangle inset by `inset` pixels: the inner fill of a frame,
    /// rasterized on its own so a backend can bake two colours into one mask.
    #[cfg(windows)]
    CornersInset { corners: [i32; 4], inset: i32 },
    /// A rounded frame. The coverage is the outer rounded rectangle; the inset
    /// inner shape is requested separately (as [`CoverageShape::CornersInset`])
    /// by the backend that bakes the border and fill into one mask.
    #[cfg(windows)]
    Frame { corners: [i32; 4], thickness: i32 },
    /// The circle inscribed in the bitmap.
    Circle,
    /// The ellipse inscribed in the bitmap (an oval for a non-square bitmap).
    #[cfg(target_os = "linux")]
    Ellipse,
}

pub(crate) fn shape_coverage(
    width: usize,
    height: usize,
    shape: CoverageShape,
    samples: usize,
) -> Vec<u8> {
    match shape {
        CoverageShape::Corners(corners) => corners_coverage(
            width,
            height,
            [
                corners[0] as f32,
                corners[1] as f32,
                corners[2] as f32,
                corners[3] as f32,
            ],
            samples,
        ),
        CoverageShape::Circle => circle_coverage(width, height, samples),
        #[cfg(target_os = "linux")]
        CoverageShape::Ellipse => ellipse_coverage(width, height, samples),
        CoverageShape::Ring { radius, thickness } => ring_coverage(
            width,
            height,
            radius as f32,
            thickness as f32,
            samples,
        ),
        CoverageShape::RingCorners { corners, thickness } => ring_corners_coverage(
            width,
            height,
            [
                corners[0] as f32,
                corners[1] as f32,
                corners[2] as f32,
                corners[3] as f32,
            ],
            thickness as f32,
            samples,
        ),
        #[cfg(windows)]
        CoverageShape::Frame {
            corners,
            thickness: _,
        } => corners_coverage(
            width,
            height,
            [
                corners[0] as f32,
                corners[1] as f32,
                corners[2] as f32,
                corners[3] as f32,
            ],
            samples,
        ),
        #[cfg(windows)]
        CoverageShape::CornersInset { corners, inset } => {
            let inset = inset.max(0) as f32;
            let inner_width = (width as f32 - inset * 2.0).max(0.0);
            let inner_height = (height as f32 - inset * 2.0).max(0.0);
            let corners = [
                corners[0] as f32,
                corners[1] as f32,
                corners[2] as f32,
                corners[3] as f32,
            ];
            supersampled(width, height, samples, |x, y| {
                if inner_width <= 0.0 || inner_height <= 0.0 {
                    return false;
                }
                rounded_contains_corners(
                    x - inset,
                    y - inset,
                    inner_width,
                    inner_height,
                    corners,
                )
            })
        }
    }
}

/// Coverage of a rounded rectangle with independent corner radii
/// (`[top-left, top-right, bottom-right, bottom-left]`). A convex shape is
/// fully covered wherever its four pixel corners agree, so only the arcs are
/// supersampled.
pub(crate) fn corners_coverage(
    width: usize,
    height: usize,
    corners: [f32; 4],
    samples: usize,
) -> Vec<u8> {
    let width_f = width as f32;
    let height_f = height as f32;
    let limit = (width_f.min(height_f) / 2.0).max(0.0);
    let corners = corners.map(|radius| radius.clamp(0.0, limit));
    supersampled(width, height, samples, |x, y| {
        rounded_contains_corners(x, y, width_f, height_f, corners)
    })
}

/// Coverage of the circle inscribed in the bitmap.
fn circle_coverage(width: usize, height: usize, samples: usize) -> Vec<u8> {
    let width_f = width as f32;
    let height_f = height as f32;
    let radius = width_f.min(height_f) / 2.0;
    let cx = width_f / 2.0;
    let cy = height_f / 2.0;
    supersampled(width, height, samples, |x, y| {
        let dx = x - cx;
        let dy = y - cy;
        dx * dx + dy * dy <= radius * radius
    })
}

/// Coverage of the ellipse inscribed in the bitmap.
#[cfg(target_os = "linux")]
fn ellipse_coverage(width: usize, height: usize, samples: usize) -> Vec<u8> {
    let width_f = width as f32;
    let height_f = height as f32;
    let rx = (width_f / 2.0).max(0.001);
    let ry = (height_f / 2.0).max(0.001);
    let cx = rx;
    let cy = ry;
    supersampled(width, height, samples, |x, y| {
        let dx = (x - cx) / rx;
        let dy = (y - cy) / ry;
        dx * dx + dy * dy <= 1.0
    })
}

/// Coverage of a rounded outline: `thickness` pixels of the border are
/// opaque, the inset area is clear.
fn ring_coverage(
    width: usize,
    height: usize,
    radius: f32,
    thickness: f32,
    samples: usize,
) -> Vec<u8> {
    let width_f = width as f32;
    let height_f = height as f32;
    let thickness = thickness.max(0.0);
    let radius = radius.max(0.0).min(width_f.min(height_f) / 2.0);
    let inner_width = (width_f - thickness * 2.0).max(0.0);
    let inner_height = (height_f - thickness * 2.0).max(0.0);
    let inner_radius = (radius - thickness).max(0.0);
    supersampled(width, height, samples, |x, y| {
        if !rounded_contains_corners(x, y, width_f, height_f, [radius; 4]) {
            return false;
        }
        if inner_width <= 0.0 || inner_height <= 0.0 {
            return true;
        }
        !rounded_contains_corners(
            x - thickness,
            y - thickness,
            inner_width,
            inner_height,
            [inner_radius; 4],
        )
    })
}

/// Coverage of a rounded outline with independent corner radii.
fn ring_corners_coverage(
    width: usize,
    height: usize,
    corners: [f32; 4],
    thickness: f32,
    samples: usize,
) -> Vec<u8> {
    let width_f = width as f32;
    let height_f = height as f32;
    let thickness = thickness.max(0.0);
    let limit = width_f.min(height_f) / 2.0;
    let corners = corners.map(|radius| radius.clamp(0.0, limit));
    let inner_width = (width_f - thickness * 2.0).max(0.0);
    let inner_height = (height_f - thickness * 2.0).max(0.0);
    let inner_corners = corners.map(|radius| (radius - thickness).max(0.0));
    supersampled(width, height, samples, |x, y| {
        if !rounded_contains_corners(x, y, width_f, height_f, corners) {
            return false;
        }
        if inner_width <= 0.0 || inner_height <= 0.0 {
            return true;
        }
        !rounded_contains_corners(
            x - thickness,
            y - thickness,
            inner_width,
            inner_height,
            inner_corners,
        )
    })
}

/// Rasterize a coverage predicate with the convex fast path and `samples²`
/// supersampling on edge pixels.
fn supersampled(
    width: usize,
    height: usize,
    samples: usize,
    contains: impl Fn(f32, f32) -> bool,
) -> Vec<u8> {
    let mut coverage = vec![0u8; width * height];
    if width == 0 || height == 0 {
        return coverage;
    }
    let samples = samples.max(1);
    let total = (samples * samples) as f32;
    let step = 1.0 / samples as f32;
    for y in 0..height {
        let y0 = y as f32;
        let y1 = y0 + 1.0;
        for x in 0..width {
            let x0 = x as f32;
            let x1 = x0 + 1.0;
            if contains(x0, y0) && contains(x1, y0) && contains(x0, y1) && contains(x1, y1) {
                coverage[y * width + x] = 255;
                continue;
            }
            let mut inside = 0u32;
            for sy in 0..samples {
                for sx in 0..samples {
                    let px = x as f32 + (sx as f32 + 0.5) * step;
                    let py = y as f32 + (sy as f32 + 0.5) * step;
                    if contains(px, py) {
                        inside += 1;
                    }
                }
            }
            coverage[y * width + x] = ((inside as f32 / total) * 255.0).round() as u8;
        }
    }
    coverage
}

fn rounded_contains_corners(x: f32, y: f32, width: f32, height: f32, r: [f32; 4]) -> bool {
    if x < 0.0 || y < 0.0 || x > width || y > height {
        return false;
    }
    let [tl, tr, br, bl] = r;
    if x < tl && y < tl {
        return (x - tl) * (x - tl) + (y - tl) * (y - tl) <= tl * tl;
    }
    if x > width - tr && y < tr {
        return (x - (width - tr)) * (x - (width - tr)) + (y - tr) * (y - tr) <= tr * tr;
    }
    if x > width - br && y > height - br {
        return (x - (width - br)) * (x - (width - br))
            + (y - (height - br)) * (y - (height - br))
            <= br * br;
    }
    if x < bl && y > height - bl {
        return (x - bl) * (x - bl) + (y - (height - bl)) * (y - (height - bl)) <= bl * bl;
    }
    true
}
