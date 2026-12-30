// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::event::PointerKind;
use wayland_client::protocol::wl_touch;
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};

wayland_client::delegate_noop!(WindowState: ignore WpCursorShapeManagerV1);
wayland_client::delegate_noop!(WindowState: ignore WpCursorShapeDeviceV1);

#[derive(Default)]
pub(super) struct Pointer {
    pub manager: Option<WpCursorShapeManagerV1>,
    device: Option<WpCursorShapeDeviceV1>,
    theme: Option<wayland_cursor::CursorTheme>,
    surface: Option<wl_surface::WlSurface>,
    enter: Option<u32>,
    shown: Option<Cursor>,
    click: Option<(u32, Point, MouseButton)>,
    touch: Option<wl_touch::WlTouch>,
    contact: Option<(i32, Point, Point)>,
    pub long_press: Option<Instant>,
    kind: PointerKind,
}

impl Pointer {
    pub fn enter(&mut self, serial: u32) {
        self.enter = Some(serial);
        self.shown = None;
    }

    pub fn leave(&mut self) {
        self.enter = None;
        self.shown = None;
    }

    pub fn double_click(&mut self, time: u32, pos: Point, button: MouseButton) -> bool {
        let double = self.click.is_some_and(|(last, at, previous)| {
            previous == button
                && time.wrapping_sub(last) <= 500
                && (at.x - pos.x).abs() < 4.0
                && (at.y - pos.y).abs() < 4.0
        });
        self.click = (!double).then_some((time, pos, button));
        double
    }
}

pub(super) fn resize_edge(pos: Point, size: Size) -> Option<xdg_toplevel::ResizeEdge> {
    use xdg_toplevel::ResizeEdge::*;
    let x = if pos.x < 4.0 {
        -1
    } else if pos.x >= size.width - 4.0 {
        1
    } else {
        0
    };
    let y = if pos.y < 4.0 {
        -1
    } else if pos.y >= size.height - 4.0 {
        1
    } else {
        0
    };
    Some(match (x, y) {
        (-1, -1) => TopLeft,
        (-1, 1) => BottomLeft,
        (1, -1) => TopRight,
        (1, 1) => BottomRight,
        (-1, _) => Left,
        (1, _) => Right,
        (_, -1) => Top,
        (_, 1) => Bottom,
        _ => return Option::None,
    })
}

impl WindowState {
    pub(super) fn pointer_devices(
        &mut self,
        seat: &wl_seat::WlSeat,
        caps: wl_seat::Capability,
        qh: &QueueHandle<Self>,
    ) {
        if caps.contains(wl_seat::Capability::Pointer) {
            self.pointer.get_or_insert_with(|| seat.get_pointer(qh, ()));
        } else if let Some(pointer) = self.pointer.take() {
            self.input.leave();
            self.pointer_surface = None;
            self.pointer_press_serial = None;
            self.buttons = 0;
            if let Some(device) = self.input.device.take() {
                device.destroy();
            }
            if pointer.version() >= 3 {
                pointer.release();
            }
            self.dispatch(UiEvent::PointerLeave);
        }
        if caps.contains(wl_seat::Capability::Touch) {
            self.input
                .touch
                .get_or_insert_with(|| seat.get_touch(qh, ()));
        } else if let Some(touch) = self.input.touch.take() {
            self.cancel_touch();
            if touch.version() >= 3 {
                touch.release();
            }
        }
    }

    pub(super) fn apply_cursor(&mut self) {
        let (Some(pointer), Some(serial), Some(qh)) =
            (&self.pointer, self.input.enter, &self.queue_handle)
        else {
            return;
        };
        let cursor = if self.menu_under_pointer().is_some() || !self.in_content {
            Cursor::Arrow
        } else {
            self.cursor
        };
        if self.input.shown == Some(cursor) {
            return;
        }
        let (shape, names) = match cursor {
            Cursor::Arrow => (Shape::Default, ["default", "left_ptr"]),
            Cursor::Hand => (Shape::Pointer, ["pointer", "hand2"]),
            Cursor::IBeam => (Shape::Text, ["text", "xterm"]),
            Cursor::SizeWE => (Shape::EwResize, ["ew-resize", "sb_h_double_arrow"]),
            Cursor::SizeNS => (Shape::NsResize, ["ns-resize", "sb_v_double_arrow"]),
        };
        if let Some(manager) = &self.input.manager {
            let device = self
                .input
                .device
                .get_or_insert_with(|| manager.get_pointer(pointer, qh, ()));
            device.set_shape(serial, shape);
        } else {
            // Older compositors require a client-owned cursor surface. The
            // serial here must be the latest pointer enter, never a key press.
            let (Some(conn), Some(shm), Some(compositor)) =
                (&self.connection, &self.shm, &self.compositor)
            else {
                return;
            };
            if self.input.theme.is_none() {
                self.input.theme = wayland_cursor::CursorTheme::load(conn, shm.clone(), 24).ok();
            }
            let Some(theme) = &mut self.input.theme else {
                return;
            };
            let Some(image) = names.into_iter().chain(["left_ptr"]).find_map(|name| {
                theme
                    .get_cursor(name)
                    .filter(|c| c.image_count() > 0)
                    .map(|c| c[0].clone())
            }) else {
                return;
            };
            let surface = self
                .input
                .surface
                .get_or_insert_with(|| compositor.create_surface(qh, ()));
            let (x, y) = image.hotspot();
            let (w, h) = image.dimensions();
            pointer.set_cursor(serial, Some(surface), x as i32, y as i32);
            surface.attach(Some(&image), 0, 0);
            surface.damage(0, 0, w as i32, h as i32);
            surface.commit();
        }
        self.input.shown = Some(cursor);
    }

    pub(super) fn pointer_kind(&mut self, kind: PointerKind) {
        if self.input.kind != kind {
            self.input.kind = kind;
            self.dispatch(UiEvent::PointerKind(kind));
        }
    }

    pub(super) fn tick_touch(&mut self, now: Instant) {
        if self.input.long_press.is_some_and(|at| now >= at) {
            self.input.long_press = None;
            if let Some((_, _, pos)) = self.input.contact
                && self.modal_dialogs == 0
            {
                self.dispatch(UiEvent::LongPress { pos });
            }
        }
    }

    fn cancel_touch(&mut self) {
        self.input.long_press = None;
        if self.input.contact.take().is_some() {
            self.dispatch(UiEvent::PointerLeave);
            self.dispatch(UiEvent::PointerUp {
                pos: Point::new(-1.0, -1.0),
                button: MouseButton::Left,
                modifiers: PointerModifiers::NONE,
            });
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for WindowState {
    fn event(
        state: &mut Self,
        _: &wl_touch::WlTouch,
        event: wl_touch::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if state.modal_dialogs > 0 {
            state.cancel_touch();
            return;
        }
        let chrome = state.chrome_dip();
        match event {
            wl_touch::Event::Down {
                serial,
                surface,
                id,
                x,
                y,
                ..
            } if state.input.contact.is_none() => {
                state.last_serial = serial;
                let point = Point::new(x as f32, y as f32);
                if let Some(index) = state.menu.iter().position(|popup| popup.surface == surface) {
                    let _ = state.menu_hover(index, point, qh);
                    if let Some(row) = state.menu.get(index).and_then(|p| p.highlighted) {
                        let _ = state.menu_activate(index, row, qh);
                    }
                    return;
                }
                if state.surface.as_ref() != Some(&surface) {
                    return;
                }
                if point.y < chrome {
                    if state.close_hit(point.x, point.y) {
                        state.request_close();
                    } else if let (Some(seat), Some(top)) = (&state.seat, &state.toplevel) {
                        top._move(seat, serial);
                    }
                    return;
                }
                let pos = Point::new(point.x, point.y - chrome);
                state.pointer_kind(PointerKind::Touch);
                state.input.contact = Some((id, pos, pos));
                state.input.long_press = Some(Instant::now() + Duration::from_millis(500));
                state.dispatch(UiEvent::PointerDown {
                    pos,
                    button: MouseButton::Left,
                    modifiers: modifiers(state),
                });
            }
            wl_touch::Event::Motion { id, x, y, .. } => {
                if let Some((primary, origin, last)) = &mut state.input.contact
                    && *primary == id
                {
                    let pos = Point::new(x as f32, y as f32 - chrome);
                    *last = pos;
                    if (pos.x - origin.x).abs() > 6.0 || (pos.y - origin.y).abs() > 6.0 {
                        state.input.long_press = None;
                    }
                    state.dispatch(UiEvent::PointerMove { pos, buttons: 1 });
                }
            }
            wl_touch::Event::Up { id, .. } => {
                if let Some((primary, _, pos)) = state.input.contact
                    && primary == id
                {
                    state.input.contact = None;
                    state.input.long_press = None;
                    state.dispatch(UiEvent::PointerUp {
                        pos,
                        button: MouseButton::Left,
                        modifiers: modifiers(state),
                    });
                }
            }
            wl_touch::Event::Cancel => state.cancel_touch(),
            _ => {}
        }
    }
}

#[test]
fn click_timestamps_wrap_and_edges_exclude_content() {
    let mut input = Pointer::default();
    let pos = Point::new(12.0, 20.0);
    assert!(!input.double_click(u32::MAX - 5, pos, MouseButton::Left));
    assert!(input.double_click(7, pos, MouseButton::Left));
    assert!(!input.double_click(8, pos, MouseButton::Left));
    let size = Size::new(300.0, 100.0);
    assert_eq!(resize_edge(pos, size), None);
    assert_eq!(
        resize_edge(Point::new(299.0, 99.0), size),
        Some(xdg_toplevel::ResizeEdge::BottomRight)
    );
}
