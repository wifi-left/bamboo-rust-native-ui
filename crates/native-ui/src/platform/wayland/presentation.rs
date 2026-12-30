// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::geometry::PxRect;

pub(super) struct Output {
    pub name: u32,
    pub proxy: wl_output::WlOutput,
    pub entered: bool,
    pub pixels: Size,
    pub factor: i32,
}

impl WindowState {
    pub(super) fn update_output(&mut self) {
        // Until the first enter, use the first known output. While spanning
        // displays, the highest scale keeps the denser part sharp.
        let output = self
            .outputs
            .iter()
            .filter(|o| o.entered)
            .max_by_key(|o| o.factor)
            .or_else(|| self.outputs.first());
        let factor = output.map_or(1, |o| o.factor);
        let pixels = output.map_or(Size::new(1280.0, 800.0), |o| o.pixels);
        let scale = if self.viewport.is_some() {
            self.preferred_scale.unwrap_or(factor as f32)
        } else if self.surface.as_ref().is_some_and(|s| s.version() >= 3) {
            factor as f32
        } else {
            1.0
        };
        self.output_size = Size::new(pixels.width / scale, pixels.height / scale);
        if self.scale != scale {
            self.scale = scale;
            self.dpi = scale * 96.0;
            self.pixels_w = 0;
            self.hide_tooltip();
            if let Some(qh) = self.queue_handle.clone() {
                for index in 0..self.menu.len() {
                    if self.menu[index].configured {
                        let _ = self.ensure_menu_buffer(index, &qh);
                    }
                }
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for WindowState {
    fn event(
        state: &mut Self,
        proxy: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.iter_mut().find(|o| o.proxy == *proxy) else {
            return;
        };
        match event {
            wl_output::Event::Mode {
                width,
                height,
                flags: WEnum::Value(flags),
                ..
            } if flags.contains(wl_output::Mode::Current) && width > 0 && height > 0 => {
                output.pixels = Size::new(width as f32, height as f32);
            }
            wl_output::Event::Scale { factor } if factor > 0 => output.factor = factor,
            _ => return,
        }
        state.update_output();
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for WindowState {
    fn event(
        state: &mut Self,
        proxy: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.surface.as_ref() != Some(proxy) {
            return;
        }
        let (output, entered) = match event {
            wl_surface::Event::Enter { output } => (output, true),
            wl_surface::Event::Leave { output } => (output, false),
            _ => return,
        };
        if let Some(o) = state.outputs.iter_mut().find(|o| o.proxy == output) {
            o.entered = entered;
            state.update_output();
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for WindowState {
    fn event(
        state: &mut Self,
        proxy: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.frame_callback.as_ref() == Some(proxy) {
            state.frame_callback = None;
        }
    }
}

pub(super) fn map_buffer(
    surface: &wl_surface::WlSurface,
    viewport: Option<&wp_viewport::WpViewport>,
    logical: Size,
    scale: f32,
) {
    if let Some(viewport) = viewport {
        viewport.set_destination(
            logical.width.round().max(1.0) as i32,
            logical.height.round().max(1.0) as i32,
        );
    } else if surface.version() >= 3 {
        surface.set_buffer_scale(scale as i32);
    }
}

pub(super) fn damage(surface: &wl_surface::WlSurface, rect: PxRect) {
    if surface.version() >= 4 {
        surface.damage_buffer(rect.left, rect.top, rect.width(), rect.height());
    } else {
        // damage_buffer was added in v4. Older surfaces take logical coordinates.
        surface.damage(0, 0, i32::MAX, i32::MAX);
    }
}

pub(super) fn bounds(width: usize, height: usize) -> PxRect {
    PxRect {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
    }
}

pub(super) fn content_damage(rect: Rect, scale: f32, title: usize, full: PxRect) -> Option<PxRect> {
    let mut px = rect.to_px(scale);
    px.top += title as i32;
    px.bottom += title as i32;
    px.intersect(full)
}

/// Copy only changes this buffer missed while the compositor held it.
/// Both slices belong to equally sized, independent SHM mappings.
pub(super) fn repair(src: &[u8], dst: &mut [u8], stride: usize, area: PxRect) {
    let start = area.top as usize * stride;
    let end = area.bottom as usize * stride;
    if area.width() as usize * 4 == stride {
        dst[start..end].copy_from_slice(&src[start..end]);
    } else {
        for row in (start..end).step_by(stride) {
            let span = row + area.left as usize * 4..row + area.right as usize * 4;
            dst[span.clone()].copy_from_slice(&src[span]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_rounds_outward_and_skips_the_title_bar() {
        let rect = Rect::new(1.0, 0.0, 3.0, 4.0);
        let area = content_damage(rect, 1.5, 2, bounds(6, 6)).unwrap();
        assert_eq!(
            area,
            PxRect {
                left: 1,
                top: 2,
                right: 5,
                bottom: 6
            }
        );
        let mut dst = [0; 144];
        repair(&[7; 144], &mut dst, 24, area);
        for y in 0..6 {
            for x in 0..6 {
                let expected = if y >= 2 && (1..5).contains(&x) { 7 } else { 0 };
                assert_eq!(dst[(y * 6 + x) * 4], expected);
            }
        }
    }

    #[test]
    fn a_buffer_can_miss_more_than_one_frame() {
        let mut dst = [0; 64];
        let mut src = dst;
        src[0..4].fill(1);
        src[60..64].fill(2);
        let first = bounds(1, 1);
        let last = PxRect {
            left: 3,
            top: 3,
            right: 4,
            bottom: 4,
        };
        repair(&src, &mut dst, 16, first.union(last));
        assert_eq!(src, dst);
    }
}
