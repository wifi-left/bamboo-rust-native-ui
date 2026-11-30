// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Linux/X11 platform layer (P3).
//!
//! A pure-Rust `x11rb` connection owns one window, a BGRA back buffer painted
//! by [`SoftwareCanvas`](crate::backend::linux::software::SoftwareCanvas), and
//! a MIT-SHM (or `PutImage`) presenter. The event loop polls the X11 socket
//! with a timeout derived from the framework timers; idle windows block.

use std::collections::HashSet;
use std::io;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, EventMask, Gcontext, ImageFormat, KeyButMask, PropMode,
    SelectionNotifyEvent, SelectionRequestEvent, StackMode, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::a11y::AnnouncementPriority;
use crate::backend::linux::software::{SoftwareCanvas, SoftwareResources};
use crate::backend::Renderer;
use crate::color::Rgba;
use crate::dialog::{Dialog, DialogId, MessageIcon};
use crate::event::{
    Cursor, Event as UiEvent, KeyCode, KeyEvent, MouseButton, PointerModifiers,
};
use crate::geometry::{Point, Rect, Size};
use crate::host::{CloseReason, Host, PaintCtx, WindowVisualState};
use crate::hotkey::Hotkey;
use crate::menu::{Menu, MenuBarModel, MenuSource};
use crate::notification::{Notification, NotificationResult};
use crate::theme::{Palette, ThemeSettings};
use crate::tray::TrayIcon;
use crate::ui::UiHost;
use crate::WidgetId;

use super::RunResult;

/// Marker for "a notch scrolls a page" in [`wheel_lines`].
pub const WHEEL_PAGE_LINES: f32 = 100.0;

/// Lines a wheel notch scrolls. X11 has no portable system setting; 3 lines
/// matches the Windows default.
pub fn wheel_lines() -> f32 {
    3.0
}

const CARET_BLINK: Duration = Duration::from_millis(530);
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

// ---------------------------------------------------------------------------
// Keyboard
// ---------------------------------------------------------------------------

struct KeyMap {
    min: u8,
    per: usize,
    keysyms: Vec<u32>,
}

impl KeyMap {
    fn new(conn: &RustConnection) -> io::Result<Self> {
        let setup = conn.setup();
        let min = setup.min_keycode;
        let count = setup.max_keycode.saturating_sub(min).saturating_add(1);
        let reply = conn
            .get_keyboard_mapping(min, count)
            .map_err(io_other)?
            .reply()
            .map_err(io_other)?;
        Ok(Self {
            min,
            per: reply.keysyms_per_keycode as usize,
            keysyms: reply.keysyms,
        })
    }

    fn refresh(&mut self, conn: &RustConnection) {
        if let Ok(map) = Self::new(conn) {
            *self = map;
        }
    }

    fn keysym(&self, keycode: u8, shift: bool, caps: bool) -> u32 {
        let index = keycode.saturating_sub(self.min) as usize;
        let base = index * self.per;
        let level = usize::from(shift ^ caps);
        self.keysyms
            .get(base + level)
            .or_else(|| self.keysyms.get(base))
            .copied()
            .unwrap_or(0)
    }
}

fn keysym_char(keysym: u32) -> Option<char> {
    match keysym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym),
        0x0100_0000..=0x0110_ffff => char::from_u32(keysym & 0x00ff_ffff),
        _ => None,
    }
}

fn keysym_key(keysym: u32) -> Option<KeyCode> {
    let code = match keysym {
        0xff08 => KeyCode::Backspace,
        0xff09 => KeyCode::Tab,
        0xff0d => KeyCode::Enter,
        0xff1b => KeyCode::Escape,
        0x20 => KeyCode::Space,
        0xff51 => KeyCode::Left,
        0xff52 => KeyCode::Up,
        0xff53 => KeyCode::Right,
        0xff54 => KeyCode::Down,
        0xff50 => KeyCode::Home,
        0xff57 => KeyCode::End,
        0xff55 => KeyCode::PageUp,
        0xff56 => KeyCode::PageDown,
        0xff63 => KeyCode::Insert,
        0xffff => KeyCode::Delete,
        0xffbe..=0xffd5 => KeyCode::Function((keysym - 0xffbe + 1) as u8),
        _ => {
            let ch = keysym_char(keysym)?;
            if ch.is_ascii_alphabetic() {
                KeyCode::Letter(ch.to_ascii_uppercase() as u8 - b'A')
            } else if ch.is_ascii_digit() {
                KeyCode::Digit(ch as u8 - b'0')
            } else {
                return None;
            }
        }
    };
    Some(code)
}

// ---------------------------------------------------------------------------
// SHM
// ---------------------------------------------------------------------------

struct ShmBuffer {
    seg: u32,
    shmid: i32,
    ptr: *mut u8,
}

impl ShmBuffer {
    fn new(conn: &RustConnection, width: u16, height: u16) -> Option<Self> {
        let present = conn
            .query_extension(b"MIT-SHM")
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.present)
            .unwrap_or(false);
        if !present {
            return None;
        }
        let len = width as usize * height as usize * 4;
        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600) };
        if shmid < 0 {
            return None;
        }
        let ptr = unsafe { libc::shmat(shmid, std::ptr::null(), 0) };
        if ptr as isize == -1 {
            unsafe {
                libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            }
            return None;
        }
        let seg = conn.generate_id().ok()?;
        if conn.shm_attach(seg, shmid as u32, false).is_err() {
            unsafe {
                libc::shmdt(ptr);
                libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            }
            return None;
        }
        Some(Self {
            seg,
            shmid,
            ptr: ptr as *mut u8,
        })
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        unsafe {
            libc::shmdt(self.ptr as *mut libc::c_void);
            libc::shmctl(self.shmid, libc::IPC_RMID, std::ptr::null_mut());
        }
    }
}

// ---------------------------------------------------------------------------
// Window state
// ---------------------------------------------------------------------------

struct WindowState {
    conn: RustConnection,
    win: Window,
    gc: Gcontext,
    depth: u8,
    wm_delete: Atom,
    shm: Option<ShmBuffer>,
    software: SoftwareResources,
    buffer: Vec<u8>,
    pixels_w: u16,
    pixels_h: u16,
    size: Size,
    dpi: f32,
    dirty: Vec<Rect>,
    painter: crate::painter::Painter,
    host: Option<Box<dyn Host>>,
    running: bool,
    visible: bool,
    active: bool,
    visual: WindowVisualState,
    position: Point,
    animation: Option<(Instant, Duration)>,
    caret: Option<Rect>,
    caret_on: bool,
    caret_next: Option<Instant>,
    cursors: [u32; 5],
    cursor: Cursor,
    keymap: KeyMap,
    pressed: HashSet<u8>,
    clipboard: String,
    clipboard_atom: Atom,
    utf8_atom: Atom,
    selection_property: Atom,
    selection_owned: bool,
    last_click: Option<(Instant, Point, MouseButton)>,
    invalidation_count: u64,
    menu_bar: Option<MenuBarModel>,
    title: String,
    theme: ThemeSettings,
    dark: bool,
}

impl WindowState {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    fn full(&self) -> Rect {
        Rect::from_size(self.size)
    }

    fn invalidate(&mut self, rect: Rect) {
        if let Some(rect) = rect.intersect(self.full()) {
            if !rect.is_empty() {
                self.dirty.push(rect);
                self.invalidation_count = self.invalidation_count.saturating_add(1);
            }
        }
    }

    fn invalidate_all(&mut self) {
        self.invalidate(self.full());
    }

    fn with_host<R>(
        &mut self,
        f: impl FnOnce(&mut dyn Host, &mut WindowHandle<'_>) -> R,
    ) -> Option<R> {
        let mut host = self.host.take()?;
        let result = {
            let mut window = WindowHandle { state: self };
            f(host.as_mut(), &mut window)
        };
        self.host = Some(host);
        Some(result)
    }

    fn dispatch(&mut self, event: UiEvent) {
        let _ = self.with_host(|host, window| host.event(&event, window));
    }

    fn set_caret_rect(&mut self, rect: Option<Rect>) {
        self.caret = rect;
        self.caret_on = true;
        self.caret_next = rect.map(|_| Instant::now() + CARET_BLINK);
    }

    fn next_deadline(&self) -> Option<Instant> {
        let animation = self.animation.map(|(at, _)| at);
        match (animation, self.caret_next) {
            (Some(a), Some(c)) => Some(a.min(c)),
            (Some(a), None) => Some(a),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        }
    }

    fn fire_timers(&mut self) {
        let now = Instant::now();
        if let Some((at, interval)) = self.animation {
            if now >= at {
                self.animation = Some((now + interval, interval));
                let _ = self.with_host(|host, window| host.timer(window));
            }
        }
        if let Some(next) = self.caret_next {
            if now >= next {
                self.caret_on = !self.caret_on;
                if let Some(rect) = self.caret {
                    self.invalidate(rect);
                }
                self.caret_next = Some(now + CARET_BLINK);
            }
        }
    }

    fn paint(&mut self) -> io::Result<()> {
        if self.dirty.is_empty() {
            return Ok(());
        }
        let dirty = std::mem::take(&mut self.dirty);
        let width = self.pixels_w as usize;
        let height = self.pixels_h as usize;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let dpi = self.dpi;
        let scale = self.scale();
        let size = self.size;
        let caret_on = self.caret_on;
        let caret;
        {
            let painter = &self.painter;
            let mut canvas = SoftwareCanvas::new(
                &mut self.buffer,
                width,
                height,
                scale,
                dpi,
                &mut self.software,
            );
            let mut ctx = PaintCtx {
                painter,
                canvas: &mut canvas,
                dirty: &dirty,
                size,
                dpi,
                editing: None,
                caret_on,
                overlay: false,
                overlay_first: false,
                caret: None,
            };
            let Some(mut host) = self.host.take() else {
                return Ok(());
            };
            host.paint(&mut ctx);
            self.host = Some(host);
            caret = ctx.caret;
        }
        self.present(&dirty)?;
        if caret != self.caret {
            self.set_caret_rect(caret);
        }
        Ok(())
    }

    fn present(&mut self, dirty: &[Rect]) -> io::Result<()> {
        let scale = self.scale();
        let rects: Vec<(i16, i16, u16, u16)> = dirty
            .iter()
            .filter_map(|rect| {
                let px = rect.to_px(scale);
                let left = px.left.clamp(0, self.pixels_w as i32) as i16;
                let top = px.top.clamp(0, self.pixels_h as i32) as i16;
                let right = px.right.clamp(0, self.pixels_w as i32) as i16;
                let bottom = px.bottom.clamp(0, self.pixels_h as i32) as i16;
                (right > left && bottom > top)
                    .then_some((left, top, (right - left) as u16, (bottom - top) as u16))
            })
            .collect();
        if rects.is_empty() {
            return Ok(());
        }
        let full_w = self.pixels_w;
        let full_h = self.pixels_h;
        if let Some(shm) = self.shm.as_mut() {
            for &(x, y, w, h) in &rects {
                let stride = full_w as usize * 4;
                let x0 = x as usize * 4;
                let wb = w as usize * 4;
                for row in 0..h as usize {
                    let src = (y as usize + row) * stride + x0;
                    let dst = (y as usize + row) * stride + x0;
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            self.buffer.as_ptr().add(src),
                            shm.ptr.add(dst),
                            wb,
                        );
                    }
                }
                let _ = self.conn.shm_put_image(
                    self.win,
                    self.gc,
                    full_w,
                    full_h,
                    x as u16,
                    y as u16,
                    w,
                    h,
                    x,
                    y,
                    self.depth,
                    u8::from(ImageFormat::Z_PIXMAP),
                    false,
                    shm.seg,
                    0,
                );
            }
        } else {
            for &(x, y, w, h) in &rects {
                let stride = full_w as usize * 4;
                let mut data = vec![0u8; w as usize * h as usize * 4];
                for row in 0..h as usize {
                    let src = (y as usize + row) * stride + x as usize * 4;
                    let dst = row * w as usize * 4;
                    data[dst..dst + w as usize * 4]
                        .copy_from_slice(&self.buffer[src..src + w as usize * 4]);
                }
                let _ = self.conn.put_image(
                    ImageFormat::Z_PIXMAP,
                    self.win,
                    self.gc,
                    w,
                    h,
                    x,
                    y,
                    0,
                    self.depth,
                    &data,
                );
            }
        }
        let _ = self.conn.flush();
        Ok(())
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Expose(expose) => {
                if expose.count == 0 {
                    self.invalidate_all();
                }
            }
            Event::ConfigureNotify(configure) => {
                if configure.width != self.pixels_w || configure.height != self.pixels_h {
                    self.resize(configure.width, configure.height);
                }
            }
            Event::ClientMessage(message) => {
                if message.format == 32
                    && message.data.as_data32()[0] == self.wm_delete
                {
                    let close = self
                        .with_host(|host, window| host.close_requested(CloseReason::User, window))
                        .unwrap_or(true);
                    if close {
                        self.running = false;
                    }
                }
            }
            Event::DestroyNotify(_) => self.running = false,
            Event::ButtonPress(button) => self.button_press(button),
            Event::ButtonRelease(button) => self.button_release(button),
            Event::MotionNotify(motion) => {
                let scale = self.scale();
                let buttons = button_mask(motion.state);
                self.dispatch(UiEvent::PointerMove {
                    pos: Point::new(motion.event_x as f32 / scale, motion.event_y as f32 / scale),
                    buttons,
                });
            }
            Event::EnterNotify(enter) => {
                let scale = self.scale();
                self.dispatch(UiEvent::PointerMove {
                    pos: Point::new(enter.event_x as f32 / scale, enter.event_y as f32 / scale),
                    buttons: button_mask(enter.state),
                });
            }
            Event::LeaveNotify(_) => self.dispatch(UiEvent::PointerLeave),
            Event::KeyPress(key) => self.key_press(key),
            Event::KeyRelease(key) => self.key_release(key),
            Event::FocusIn(_) => {
                self.active = true;
                let _ = self.with_host(|host, window| host.activated(true, window));
            }
            Event::FocusOut(_) => {
                self.active = false;
                let _ = self.with_host(|host, window| host.activated(false, window));
            }
            Event::MappingNotify(_) => self.keymap.refresh(&self.conn),
            Event::SelectionRequest(request) => self.selection_request(request),
            _ => {}
        }
    }

    fn resize(&mut self, width: u16, height: u16) {
        if width == 0 || height == 0 {
            return;
        }
        self.pixels_w = width;
        self.pixels_h = height;
        let scale = self.scale();
        self.size = Size::new(width as f32 / scale, height as f32 / scale);
        self.buffer = vec![0u8; width as usize * height as usize * 4];
        if let Some(old) = self.shm.take() {
            let _ = self.conn.shm_detach(old.seg);
        }
        self.shm = ShmBuffer::new(&self.conn, width, height);
        let size = self.size;
        let dpi = self.dpi;
        let _ = self.with_host(|host, window| host.resize(size, dpi, window));
        self.invalidate_all();
    }

    fn button_press(&mut self, event: x11rb::protocol::xproto::ButtonPressEvent) {
        let scale = self.scale();
        let pos = Point::new(event.event_x as f32 / scale, event.event_y as f32 / scale);
        match event.detail {
            4 | 5 => {
                let delta = if event.detail == 4 { 1.0 } else { -1.0 };
                self.dispatch(UiEvent::Wheel {
                    pos,
                    delta_x: 0.0,
                    delta_y: delta,
                });
            }
            6 | 7 => {
                let delta = if event.detail == 6 { 1.0 } else { -1.0 };
                self.dispatch(UiEvent::Wheel {
                    pos,
                    delta_x: delta,
                    delta_y: 0.0,
                });
            }
            _ => {
                let Some(button) = mouse_button(event.detail) else {
                    return;
                };
                let modifiers = pointer_modifiers(event.state);
                self.dispatch(UiEvent::PointerDown {
                    pos,
                    button,
                    modifiers,
                });
                let now = Instant::now();
                if let Some((last, last_pos, last_button)) = self.last_click {
                    if last_button == button
                        && now.duration_since(last) <= DOUBLE_CLICK
                        && (last_pos.x - pos.x).abs() < 4.0
                        && (last_pos.y - pos.y).abs() < 4.0
                    {
                        self.dispatch(UiEvent::PointerDoubleClick { pos, button });
                        self.last_click = None;
                    } else {
                        self.last_click = Some((now, pos, button));
                    }
                } else {
                    self.last_click = Some((now, pos, button));
                }
            }
        }
    }

    fn button_release(&mut self, event: x11rb::protocol::xproto::ButtonReleaseEvent) {
        let Some(button) = mouse_button(event.detail) else {
            return;
        };
        let scale = self.scale();
        self.dispatch(UiEvent::PointerUp {
            pos: Point::new(event.event_x as f32 / scale, event.event_y as f32 / scale),
            button,
            modifiers: pointer_modifiers(event.state),
        });
    }

    fn key_press(&mut self, event: x11rb::protocol::xproto::KeyPressEvent) {
        let shift = event.state.contains(KeyButMask::SHIFT);
        let caps = event.state.contains(KeyButMask::LOCK);
        let ctrl = event.state.contains(KeyButMask::CONTROL);
        let alt = event.state.contains(KeyButMask::MOD1);
        let keysym = self.keymap.keysym(event.detail, shift, caps);
        let repeat = !self.pressed.insert(event.detail);
        let code = keysym_key(keysym).unwrap_or(KeyCode::Other(keysym as u16));
        let key = KeyEvent {
            code,
            vk: code.to_vk().unwrap_or(0),
            ctrl,
            shift,
            alt,
            repeat,
        };
        self.dispatch(UiEvent::Key(key));
        if !ctrl && !alt {
            if let Some(ch) = keysym_char(keysym) {
                if !ch.is_control() {
                    self.dispatch(UiEvent::Char(ch));
                }
            }
        }
    }

    fn key_release(&mut self, event: x11rb::protocol::xproto::KeyReleaseEvent) {
        self.pressed.remove(&event.detail);
        let shift = event.state.contains(KeyButMask::SHIFT);
        let caps = event.state.contains(KeyButMask::LOCK);
        let ctrl = event.state.contains(KeyButMask::CONTROL);
        let alt = event.state.contains(KeyButMask::MOD1);
        let keysym = self.keymap.keysym(event.detail, shift, caps);
        let code = keysym_key(keysym).unwrap_or(KeyCode::Other(keysym as u16));
        self.dispatch(UiEvent::KeyUp(KeyEvent {
            code,
            vk: code.to_vk().unwrap_or(0),
            ctrl,
            shift,
            alt,
            repeat: false,
        }));
    }

    fn selection_request(&mut self, request: SelectionRequestEvent) {
        if request.selection != self.clipboard_atom || !self.selection_owned {
            return;
        }
        let property = if request.property == Atom::from(0u32) {
            request.target
        } else {
            request.property
        };
        let supported = request.target == self.utf8_atom || request.target == AtomEnum::STRING.into();
        if supported {
            let type_ = if request.target == self.utf8_atom {
                self.utf8_atom
            } else {
                AtomEnum::STRING.into()
            };
            let _ = self.conn.change_property8(
                PropMode::REPLACE,
                request.requestor,
                property,
                type_,
                self.clipboard.as_bytes(),
            );
        }
        let event = SelectionNotifyEvent {
            response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: if supported { property } else { Atom::from(0u32) },
        };
        let _ = self
            .conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    fn paste(&mut self) -> Option<String> {
        let _ = self.conn.convert_selection(
            self.win,
            self.clipboard_atom,
            self.utf8_atom,
            self.selection_property,
            0u32,
        );
        let _ = self.conn.flush();
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            while let Ok(Some(event)) = self.conn.poll_for_event() {
                match event {
                    Event::SelectionNotify(notify) => {
                        if notify.property == Atom::from(0u32) {
                            return None;
                        }
                        let reply = self
                            .conn
                            .get_property(
                                true,
                                self.win,
                                notify.property,
                                Atom::from(0u32),
                                0,
                                1 << 20,
                            )
                            .ok()?
                            .reply()
                            .ok()?;
                        return Some(String::from_utf8_lossy(&reply.value).into_owned());
                    }
                    Event::SelectionRequest(request) => self.selection_request(request),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        None
    }

    fn set_title(&mut self, title: &str) {
        self.title = title.to_string();
        let _ = self.conn.change_property8(
            PropMode::REPLACE,
            self.win,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        );
        let _ = self.conn.change_property8(
            PropMode::REPLACE,
            self.win,
            self.utf8_atom_name(),
            self.utf8_atom,
            title.as_bytes(),
        );
        let _ = self.conn.flush();
    }

    fn utf8_atom_name(&self) -> Atom {
        self.utf8_atom
    }

    fn set_cursor(&mut self, cursor: Cursor) {
        if self.cursor == cursor {
            return;
        }
        self.cursor = cursor;
        let _ = self.conn.change_window_attributes(
            self.win,
            &ChangeWindowAttributesAux {
                cursor: Some(self.cursors[cursor_index(cursor)]),
                ..Default::default()
            },
        );
        let _ = self.conn.flush();
    }
}

// ---------------------------------------------------------------------------
// Window handle
// ---------------------------------------------------------------------------

pub struct WindowHandle<'a> {
    state: &'a mut WindowState,
}

impl WindowHandle<'_> {
    pub fn invalidate(&mut self, rect: Rect) {
        self.state.invalidate(rect);
    }

    pub fn invalidate_all(&mut self) {
        self.state.invalidate_all();
    }

    pub fn invalidate_force(&mut self, rect: Rect) {
        self.state.invalidate(rect);
    }

    pub fn invalidate_all_force(&mut self) {
        self.state.invalidate_all();
    }

    pub fn size(&self) -> Size {
        self.state.size
    }

    pub fn start_drag(&mut self, _data: crate::drag::DragData) -> bool {
        false
    }

    pub fn set_system_drag_enabled(&mut self, _enabled: bool) {}
    pub fn system_drag_enabled(&self) -> bool {
        false
    }

    /// X11 window id as an `isize` (diagnostics).
    pub fn hwnd(&self) -> isize {
        self.state.win as isize
    }

    pub fn is_foreground(&self) -> bool {
        self.state.active
    }

    pub fn dpi(&self) -> f32 {
        self.state.dpi
    }

    pub fn scale(&self) -> f32 {
        self.state.scale()
    }

    pub fn set_animation_timer(&mut self, interval: Option<Duration>) {
        self.state.animation = interval.map(|d| (Instant::now() + d, d));
    }

    pub fn set_cursor(&mut self, cursor: Cursor) {
        self.state.set_cursor(cursor);
    }

    // -----------------------------------------------------------------------
    // Windows-only surface, stubbed so cross-platform applications compile
    // without `cfg`. These are documented as Windows only; Linux parity
    // (menus/dialogs via GTK/XDG portal, trays, hotkeys, AT-SPI) is P5.
    // -----------------------------------------------------------------------

    /// Windows only: always `false` on Linux (no tooltip host).
    pub fn tooltip_visible(&self) -> bool {
        false
    }

    /// Windows only: always `false` on Linux (no native popup menu).
    pub fn menu_active(&self) -> bool {
        false
    }

    /// Alias for [`WindowHandle::menu_active`].
    pub fn is_menu_open(&self) -> bool {
        false
    }

    /// Windows only: always `None` on Linux.
    pub fn active_menu_widget(&self) -> Option<WidgetId> {
        None
    }

    /// Windows only: always `None` on Linux.
    pub fn active_menu_source(&self) -> Option<MenuSource> {
        None
    }

    /// Windows only: no popup is shown on Linux.
    pub fn open_menu(
        &mut self,
        _widget: WidgetId,
        _menu: Menu,
        _anchor: Point,
        _avoid: Option<Rect>,
    ) {
    }

    /// Windows only: `false` on Linux (nothing was queued).
    pub fn menu_click(&mut self, _widget: WidgetId, _command: u32) -> bool {
        false
    }

    /// Windows only: the model is kept for [`WindowHandle::menu_bar`] but no
    /// native bar is drawn (GTK menus are P5).
    pub fn set_menu_bar(&mut self, menu_bar: Option<MenuBarModel>) {
        self.state.menu_bar = menu_bar;
    }

    /// The menu bar model passed to [`WindowBuilder::menu_bar`] or
    /// [`WindowHandle::set_menu_bar`]; no native bar is drawn on Linux.
    pub fn menu_bar(&self) -> Option<&MenuBarModel> {
        self.state.menu_bar.as_ref()
    }

    /// Windows only: always `false` on Linux (no native menu bar).
    pub fn menu_bar_installed(&self) -> bool {
        false
    }

    /// Edit the stored model; returns whether it changed. No native redraw
    /// follows on Linux (menus are Windows only).
    pub fn edit_menu_bar(&mut self, edit: impl FnOnce(&mut MenuBarModel) -> bool) -> bool {
        let Some(model) = self.state.menu_bar.as_mut() else {
            return false;
        };
        edit(model)
    }

    /// Windows only: no-op on Linux.
    pub fn dismiss_menu(&mut self) {}

    /// Windows only: always `false` on Linux.
    pub fn edit_open_menu(&mut self, _edit: impl FnOnce(&mut Menu)) -> bool {
        false
    }

    /// Alias for [`WindowHandle::dismiss_menu`].
    pub fn dismiss_context_menu(&mut self) {}

    /// Windows only: no dialog is shown; `DialogId(0)` is returned and no
    /// [`crate::Host::dialog_finished`] follows (GTK/XDG portal is P5).
    pub fn show_color_window(&mut self, _initial: Rgba, _allow_alpha: bool) -> DialogId {
        DialogId(0)
    }

    /// Windows only: no dialog is shown; see
    /// [`WindowHandle::show_color_window`].
    pub fn show_dialog(&mut self, dialog: impl Into<Dialog>) -> DialogId {
        let _ = dialog.into();
        DialogId(0)
    }

    /// Windows only: no-op on Linux.
    pub fn set_tray_icon(&mut self, _tray: Option<TrayIcon>) {}

    /// Windows only: always `false` on Linux.
    pub fn set_tray_icon_at(&mut self, _id: u32, _tray: Option<TrayIcon>) -> bool {
        false
    }

    /// Windows only: always `false` on Linux.
    pub fn tray_icon_visible(&self) -> bool {
        false
    }

    /// Windows only: always `false` on Linux.
    pub fn register_notification_shortcut(&self, _display_name: &str) -> bool {
        false
    }

    /// Windows only: reports [`NotificationResult::Failed`] on Linux.
    pub fn notify(&mut self, _notification: &Notification) -> NotificationResult {
        NotificationResult::Failed
    }

    /// Windows only: always `false` on Linux.
    pub fn show_tray_balloon(&mut self, _title: &str, _text: &str, _icon: MessageIcon) -> bool {
        false
    }

    /// Windows only: always `false` on Linux.
    pub fn show_tray_balloon_on(
        &mut self,
        _id: u32,
        _title: &str,
        _text: &str,
        _icon: MessageIcon,
    ) -> bool {
        false
    }

    /// Windows only: always `false` on Linux (`XGrabKey` is P5).
    pub fn register_hotkey(&mut self, _hotkey: Hotkey) -> bool {
        false
    }

    /// Windows only: always empty on Linux.
    pub fn registered_hotkeys(&self) -> Vec<Hotkey> {
        Vec::new()
    }

    /// Windows only: always empty on Linux.
    pub fn registered_window_hotkeys(&self) -> &[(Hotkey, u32)] {
        &[]
    }

    /// Windows only: always `false` on Linux.
    pub fn unregister_hotkey(&mut self, _hotkey: Hotkey) -> bool {
        false
    }

    /// Windows only: always `false` on Linux.
    pub fn register_window_hotkey(&mut self, _hotkey: Hotkey, _command: u32) -> bool {
        false
    }

    /// Windows only: always `false` on Linux.
    pub fn unregister_window_hotkey(&mut self, _hotkey: Hotkey) -> bool {
        false
    }

    /// Windows only: no-op on Linux.
    pub fn clear_window_hotkeys(&mut self) {}

    /// Windows only: always empty on Linux.
    pub fn window_hotkeys(&self) -> Vec<(Hotkey, u32)> {
        Vec::new()
    }

    /// Windows only: always empty on Linux.
    pub fn menu_hotkeys(&self) -> Vec<(Hotkey, u32)> {
        Vec::new()
    }

    /// Windows only: no-op on Linux.
    pub fn begin_hotkey_capture(&mut self) {}

    /// Windows only: no-op on Linux.
    pub fn cancel_hotkey_capture(&mut self) {}

    /// Windows only: always `false` on Linux.
    pub fn hotkey_capture_active(&self) -> bool {
        false
    }

    /// Always `false` on Linux: non-Windows editors are painted, not native.
    pub fn edit_active(&self) -> bool {
        false
    }

    /// No-op on Linux: there is no native editor to commit.
    pub fn end_edit(&mut self) {}

    /// No-op on Linux: the UI Automation tree is Windows only (AT-SPI is P5).
    pub fn a11y_refresh(&mut self) {}

    /// No-op on Linux (AT-SPI is P5).
    pub fn a11y_focus(&mut self, _id: Option<WidgetId>) {}

    /// No-op on Linux (AT-SPI is P5).
    pub fn a11y_announce(&mut self, _text: impl Into<String>) {}

    /// No-op on Linux (AT-SPI is P5).
    pub fn a11y_announce_with(
        &mut self,
        _text: impl Into<String>,
        _priority: AnnouncementPriority,
    ) {
    }

    /// Put `text` on the X11 clipboard (ICCCM `CLIPBOARD`, `UTF8_STRING`).
    /// Always succeeds: the selection is owned until another client replaces
    /// it, so `true` mirrors the Windows contract.
    pub fn copy_text(&mut self, text: &str) -> bool {
        self.state.clipboard = text.to_string();
        self.state.selection_owned = true;
        let _ = self
            .state
            .conn
            .set_selection_owner(self.state.win, self.state.clipboard_atom, 0u32);
        let _ = self.state.conn.flush();
        true
    }

    /// Cumulative rectangle invalidations (diagnostics and benchmarks).
    pub fn invalidations(&self) -> u64 {
        self.state.invalidation_count
    }

    /// No-op on Linux: the event loop paints after every callback batch, so a
    /// request from a callback is already satisfied without re-entering the
    /// host.
    pub fn flush(&mut self) {}

    /// No-op on Linux: the portable painter composites overlays directly, so
    /// there is no cached page to resynchronise.
    pub fn resync_overlay(&mut self) {}

    /// Raise the window above its siblings without activating it, then repaint.
    pub fn raise(&mut self) {
        let _ = self.state.conn.configure_window(
            self.state.win,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        );
        let _ = self.state.conn.flush();
        self.state.invalidate_all();
    }

    /// Whether the window is mapped (Linux has no occlusion query, so this is
    /// the visibility flag the host tracks).
    pub fn exposed(&self) -> bool {
        self.state.visible
    }

    /// Number of exposed client pieces: `1` when the window is mapped, `0`
    /// otherwise (no per-rectangle exposure tracking on X11).
    pub fn visible_pieces(&self) -> usize {
        usize::from(self.state.visible)
    }

    pub fn request_close(&mut self) {
        self.state.running = false;
    }

    pub fn hide(&mut self) {
        let _ = self.state.conn.unmap_window(self.state.win);
        let _ = self.state.conn.flush();
        self.state.visible = false;
    }

    pub fn minimize(&mut self) {
        let _ = self.state.conn.unmap_window(self.state.win);
        let _ = self.state.conn.flush();
        self.state.visual = WindowVisualState::Minimized;
    }

    pub fn maximize(&mut self) {
        self.state.visual = WindowVisualState::Maximized;
    }

    pub fn restore(&mut self) {
        let _ = self.state.conn.map_window(self.state.win);
        let _ = self.state.conn.flush();
        self.state.visual = WindowVisualState::Normal;
    }

    pub fn is_visible(&self) -> bool {
        self.state.visible
    }

    pub fn is_active(&self) -> bool {
        self.state.active
    }

    pub fn visual_state(&self) -> WindowVisualState {
        self.state.visual
    }

    pub fn renderer(&self) -> Renderer {
        Renderer::Software
    }

    pub fn frame_position(&self) -> Point {
        self.state.position
    }

    pub fn show(&mut self) {
        let _ = self.state.conn.map_window(self.state.win);
        let _ = self.state.conn.flush();
        self.state.visible = true;
    }

    pub fn set_title(&mut self, title: &str) {
        self.state.set_title(title);
    }

    pub fn set_theme(&mut self, settings: ThemeSettings, dark: bool) {
        self.state.painter.set_theme(&settings, dark);
        self.state.theme = settings;
        self.state.dark = dark;
        self.state.invalidate_all();
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.state.painter.set_palette(palette);
        self.state.invalidate_all();
    }

    pub fn palette(&self) -> &Palette {
        self.state.painter.palette()
    }

    pub fn quit(&mut self, _code: i32) {
        self.state.running = false;
    }
}

impl UiHost for WindowHandle<'_> {
    fn clipboard_text(&mut self) -> Option<String> {
        self.state.paste()
    }

    fn copy_to_clipboard(&mut self, text: &str) {
        self.state.clipboard = text.to_string();
        self.state.selection_owned = true;
        let _ = self
            .state
            .conn
            .set_selection_owner(self.state.win, self.state.clipboard_atom, 0u32);
        let _ = self.state.conn.flush();
    }

    fn set_caret_rect(&mut self, rect: Option<Rect>) {
        self.state.set_caret_rect(rect);
    }
}

#[cfg(feature = "custom-backend")]
impl raw_window_handle::HasWindowHandle for WindowHandle<'_> {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        use raw_window_handle::{RawWindowHandle, XlibWindowHandle};
        let handle = XlibWindowHandle::new(self.state.win);
        Ok(unsafe {
            raw_window_handle::WindowHandle::borrow_raw(RawWindowHandle::Xlib(handle))
        })
    }
}

#[cfg(feature = "custom-backend")]
impl raw_window_handle::HasDisplayHandle for WindowHandle<'_> {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        Err(raw_window_handle::HandleError::Unavailable)
    }
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

pub struct WindowBuilder {
    title: String,
    size: Size,
    min_size: Size,
    theme: ThemeSettings,
    dark: bool,
    menu_bar: Option<MenuBarModel>,
    window_hotkeys: Vec<(crate::hotkey::Hotkey, u32)>,
    renderer: Option<Renderer>,
    #[cfg(feature = "custom-backend")]
    custom: Option<Box<dyn crate::backend::custom::CustomBackend>>,
    owner: Option<isize>,
    app_id: Option<String>,
    host: Box<dyn Host>,
}

impl WindowBuilder {
    pub fn new(host: impl Host + 'static) -> Self {
        Self {
            title: "Bamboo Native UI".to_string(),
            size: Size::new(900.0, 620.0),
            min_size: Size::new(320.0, 240.0),
            theme: ThemeSettings::default(),
            dark: true,
            menu_bar: None,
            window_hotkeys: Vec::new(),
            renderer: None,
            #[cfg(feature = "custom-backend")]
            custom: None,
            owner: None,
            app_id: None,
            host: Box::new(host),
        }
    }

    pub fn app_id(mut self, id: impl Into<String>) -> Self {
        self.app_id = Some(id.into());
        self
    }

    pub fn owner(mut self, owner: isize) -> Self {
        self.owner = Some(owner);
        self
    }

    pub fn menu_bar(mut self, menu_bar: MenuBarModel) -> Self {
        self.menu_bar = Some(menu_bar);
        self
    }

    pub fn renderer(mut self, renderer: Renderer) -> Self {
        self.renderer = Some(renderer);
        self
    }

    #[cfg(feature = "custom-backend")]
    pub fn custom_backend(
        mut self,
        backend: Box<dyn crate::backend::custom::CustomBackend>,
    ) -> Self {
        self.custom = Some(backend);
        self
    }

    pub fn window_hotkey(mut self, hotkey: crate::hotkey::Hotkey, command: u32) -> Self {
        if command != 0 {
            self.window_hotkeys.push((hotkey, command));
        }
        self
    }

    pub fn window_hotkeys(
        mut self,
        hotkeys: impl IntoIterator<Item = (crate::hotkey::Hotkey, u32)>,
    ) -> Self {
        for (hotkey, command) in hotkeys {
            self = self.window_hotkey(hotkey, command);
        }
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = Size::new(width, height);
        self
    }

    pub fn min_size(mut self, width: f32, height: f32) -> Self {
        self.min_size = Size::new(width, height);
        self
    }

    pub fn theme(mut self, settings: ThemeSettings, dark: bool) -> Self {
        self.theme = settings;
        self.dark = dark;
        self
    }

    pub fn run(self) -> RunResult<i32> {
        let (conn, screen_num) = x11rb::connect(None).map_err(io_other)?;
        let screen = conn.setup().roots[screen_num].clone();
        let dpi = screen_dpi(&conn, screen.root);
        let scale = dpi / 96.0;
        let width = (self.size.width * scale).round().max(1.0) as u16;
        let height = (self.size.height * scale).round().max(1.0) as u16;
        let win = conn.generate_id().map_err(io_other)?;
        let wm_delete = intern(&conn, b"WM_DELETE_WINDOW")?;
        let clipboard_atom = intern(&conn, b"CLIPBOARD")?;
        let utf8_atom = intern(&conn, b"UTF8_STRING")?;
        let selection_property = intern(&conn, b"BAMBOO_SELECTION")?;
        let wm_protocols = intern(&conn, b"WM_PROTOCOLS")?;
        let net_wm_name = intern(&conn, b"_NET_WM_NAME")?;
        let cursors = create_cursors(&conn)?;
        let mask = EventMask::EXPOSURE
            | EventMask::STRUCTURE_NOTIFY
            | EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::BUTTON1_MOTION
            | EventMask::BUTTON2_MOTION
            | EventMask::BUTTON3_MOTION
            | EventMask::ENTER_WINDOW
            | EventMask::LEAVE_WINDOW
            | EventMask::FOCUS_CHANGE
            | EventMask::PROPERTY_CHANGE;
        conn.create_window(
            screen.root_depth,
            win,
            screen.root,
            0,
            0,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &CreateWindowAux {
                background_pixel: Some(screen.black_pixel),
                event_mask: Some(mask),
                border_pixel: Some(screen.black_pixel),
                cursor: Some(cursors[0]),
                ..Default::default()
            },
        )
        .map_err(io_other)?;
        conn.change_property8(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            self.title.as_bytes(),
        )
        .map_err(io_other)?;
        conn.change_property8(
            PropMode::REPLACE,
            win,
            net_wm_name,
            utf8_atom,
            self.title.as_bytes(),
        )
        .map_err(io_other)?;
        conn.change_property8(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"bamboo-native-ui\0Bamboo Native UI\0",
        )
        .map_err(io_other)?;
        conn.change_property32(
            PropMode::REPLACE,
            win,
            wm_protocols,
            AtomEnum::ATOM,
            &[wm_delete],
        )
        .map_err(io_other)?;
        let gc = conn.generate_id().map_err(io_other)?;
        conn.create_gc(gc, win, &CreateGCAux::default())
            .map_err(io_other)?;
        let keymap = KeyMap::new(&conn)?;
        let mut painter = crate::painter::Painter::new();
        painter.set_theme(&self.theme, self.dark);
        let shm = ShmBuffer::new(&conn, width, height);
        let state = WindowState {
            conn,
            win,
            gc,
            depth: screen.root_depth,
            wm_delete,
            shm,
            software: SoftwareResources::new(),
            buffer: vec![0u8; width as usize * height as usize * 4],
            pixels_w: width,
            pixels_h: height,
            size: Size::new(width as f32 / scale, height as f32 / scale),
            dpi,
            dirty: Vec::new(),
            painter,
            host: Some(self.host),
            running: true,
            visible: false,
            active: false,
            visual: WindowVisualState::Normal,
            position: Point::default(),
            animation: None,
            caret: None,
            caret_on: true,
            caret_next: None,
            cursors,
            cursor: Cursor::Arrow,
            keymap,
            pressed: HashSet::new(),
            clipboard: String::new(),
            clipboard_atom,
            utf8_atom,
            selection_property,
            selection_owned: false,
            last_click: None,
            invalidation_count: 0,
            menu_bar: self.menu_bar,
            title: self.title,
            theme: self.theme,
            dark: self.dark,
        };
        let mut state = state;
        let _ = self.window_hotkeys;
        let _ = self.owner;
        let _ = self.app_id;
        let _ = self.min_size;
        #[cfg(feature = "custom-backend")]
        let _ = &self.custom;
        state.invalidate_all();
        let size = state.size;
        let dpi = state.dpi;
        let _ = state.with_host(|host, window| {
            host.resize(size, dpi, window);
            host.started(window);
        });
        let _ = state.conn.map_window(state.win);
        let _ = state.conn.flush();
        state.visible = true;
        loop {
            while let Ok(Some(event)) = state.conn.poll_for_event() {
                state.handle(event);
            }
            state.fire_timers();
            if !state.running {
                break;
            }
            state.paint().map_err(io_other)?;
            if !state.running {
                break;
            }
            let timeout = state
                .next_deadline()
                .map(|at| at.saturating_duration_since(Instant::now()))
                .map(|d| d.as_millis().min(i32::MAX as u128) as i32)
                .unwrap_or(-1);
            let fd = state.conn.stream().as_raw_fd();
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe {
                libc::poll(&mut poll, 1, timeout);
            }
        }
        let _ = state.with_host(|host, window| host.destroying(window));
        if let Some(shm) = state.shm.take() {
            let _ = state.conn.shm_detach(shm.seg);
        }
        let _ = state.conn.flush();
        Ok(0)
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn io_other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn intern(conn: &RustConnection, name: &[u8]) -> io::Result<Atom> {
    Ok(conn
        .intern_atom(false, name)
        .map_err(io_other)?
        .reply()
        .map_err(io_other)?
        .atom)
}

fn screen_dpi(conn: &RustConnection, root: Window) -> f32 {
    if let Ok(value) = std::env::var("BAMBOO_UI_DPI") {
        if let Ok(dpi) = value.parse::<f32>() {
            return dpi.clamp(72.0, 384.0);
        }
    }
    let atom = intern(conn, b"RESOURCE_MANAGER").ok();
    let Some(atom) = atom else {
        return 96.0;
    };
    let reply = conn
        .get_property(false, root, atom, AtomEnum::STRING, 0, 1 << 20)
        .ok()
        .and_then(|cookie| cookie.reply().ok());
    let Some(reply) = reply else {
        return 96.0;
    };
    let text = String::from_utf8_lossy(&reply.value);
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("Xft.dpi:") {
            if let Ok(dpi) = rest.trim().parse::<f32>() {
                return dpi.clamp(72.0, 384.0);
            }
        }
    }
    96.0
}

fn create_cursors(conn: &RustConnection) -> io::Result<[u32; 5]> {
    let font = conn.generate_id().map_err(io_other)?;
    conn.open_font(font, b"cursor").map_err(io_other)?;
    let glyphs = [68u16, 60, 152, 108, 116];
    let mut out = [0u32; 5];
    for (index, glyph) in glyphs.iter().enumerate() {
        let cursor = conn.generate_id().map_err(io_other)?;
        conn.create_glyph_cursor(
            cursor,
            font,
            font,
            *glyph,
            *glyph + 1,
            0,
            0,
            0,
            65535,
            65535,
            65535,
        )
        .map_err(io_other)?;
        out[index] = cursor;
    }
    conn.close_font(font).map_err(io_other)?;
    Ok(out)
}

fn cursor_index(cursor: Cursor) -> usize {
    match cursor {
        Cursor::Arrow => 0,
        Cursor::Hand => 1,
        Cursor::IBeam => 2,
        Cursor::SizeWE => 3,
        Cursor::SizeNS => 4,
    }
}

fn pointer_modifiers(state: KeyButMask) -> PointerModifiers {
    PointerModifiers {
        ctrl: state.contains(KeyButMask::CONTROL),
        shift: state.contains(KeyButMask::SHIFT),
    }
}

fn button_mask(state: KeyButMask) -> u32 {
    let mut mask = 0;
    if state.contains(KeyButMask::BUTTON1) {
        mask |= 1;
    }
    if state.contains(KeyButMask::BUTTON3) {
        mask |= 2;
    }
    if state.contains(KeyButMask::BUTTON2) {
        mask |= 4;
    }
    mask
}

fn mouse_button(button: u8) -> Option<MouseButton> {
    match button {
        1 => Some(MouseButton::Left),
        2 => Some(MouseButton::Middle),
        3 => Some(MouseButton::Right),
        8 => Some(MouseButton::Other(4)),
        9 => Some(MouseButton::Other(5)),
        _ => None,
    }
}
