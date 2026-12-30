// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Linux/X11 platform layer (P3).
//!
//! A pure-Rust `x11rb` connection owns one window, a BGRA back buffer painted
//! by [`SoftwareCanvas`](crate::backend::linux::software::SoftwareCanvas), and
//! a MIT-SHM (or `PutImage`) presenter. The event loop polls the X11 socket
//! with a timeout derived from the framework timers; idle windows block.

use std::collections::{HashSet, VecDeque};
use std::io;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageData, ClientMessageEvent,
    ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, Gcontext,
    GrabMode, GrabStatus, ImageFormat, KeyButMask, ModMask, PropMode, SelectionNotifyEvent,
    SelectionRequestEvent, StackMode, Window, WindowClass, CLIENT_MESSAGE_EVENT,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::a11y::AnnouncementPriority;
use crate::backend::linux::software::{SoftwareCanvas, SoftwareResources};
use crate::backend::Renderer;
use crate::color::Rgba;
use crate::dialog::{Dialog, DialogId, MessageIcon};
use crate::drag::{DragData, DropEffect};
use crate::event::{
    Cursor, Event as UiEvent, KeyCode, KeyEvent, MouseButton, PointerModifiers,
};
use crate::geometry::{Point, Rect, Size};
use crate::host::{CloseReason, Host, PaintCtx, WindowVisualState};
use crate::hotkey::{Hotkey, HotkeyModifiers};
use crate::menu::{Menu, MenuBarModel, MenuDecision, MenuEvent, MenuSource};
use crate::notification::{Notification, NotificationResult};
use crate::theme::{Palette, ThemeSettings};
use crate::tray::TrayIcon;
use crate::ui::{ContextMenuRequest, TooltipAnchor, TooltipRequest, UiHost};
use crate::WidgetId;

use super::RunResult;

mod ibus;
mod menu;
mod tooltip;

use crate::platform::linux_common::a11y_bus::A11yBus;
use crate::platform::linux_common::dialog::{self, DialogQueue};
use crate::platform::linux_common::notifications::{Notifications, Urgency};
use crate::platform::linux_common::status_notifier::StatusNotifier;
use ibus::{Ibus, IbusCommand, IbusEvent};
use menu::MenuRequest;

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

    /// Every keycode whose unshifted keysym maps to `vk`. Global hotkeys grab
    /// keycodes, so a chord is translated from the platform-neutral virtual-key
    /// code through the live keyboard map.
    fn keycodes_for_vk(&self, vk: u16) -> Vec<u8> {
        if self.per == 0 {
            return Vec::new();
        }
        let count = self.keysyms.len() / self.per;
        (0..count)
            .map(|index| (self.min as usize + index).min(u8::MAX as usize) as u8)
            .filter(|&keycode| {
                keysym_key(self.keysym(keycode, false, false)).and_then(KeyCode::to_vk)
                    == Some(vk)
            })
            .collect()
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
        // XK_Menu: the context-menu key. `Ui` matches VK_APPS (0x5D).
        0xff67 => KeyCode::Other(0x5d),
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

/// X11 modifier state as the platform-neutral [`HotkeyModifiers`]. Super
/// (`Mod4`) maps to the Win key of the shared `Hotkey` type.
fn hotkey_modifiers(state: KeyButMask) -> HotkeyModifiers {
    HotkeyModifiers {
        ctrl: state.contains(KeyButMask::CONTROL),
        shift: state.contains(KeyButMask::SHIFT),
        alt: state.contains(KeyButMask::MOD1),
        win: state.contains(KeyButMask::MOD4),
    }
}

/// The `ModMask` bits for a chord (used by `XGrabKey`). Caps Lock and Num Lock
/// are added by the grab itself, not here.
fn hotkey_grab_mask(modifiers: HotkeyModifiers) -> u16 {
    let mut mask = 0u16;
    if modifiers.shift {
        mask |= u16::from(ModMask::SHIFT);
    }
    if modifiers.ctrl {
        mask |= u16::from(ModMask::CONTROL);
    }
    if modifiers.alt {
        mask |= u16::from(ModMask::M1);
    }
    if modifiers.win {
        mask |= u16::from(ModMask::M4);
    }
    mask
}

/// Whether a keysym is a bare modifier key (Shift/Control/Alt/Super/...).
/// Shortcut capture keeps waiting when one is pressed.
fn is_modifier_keysym(keysym: u32) -> bool {
    matches!(
        keysym,
        0xffe1..=0xffee // Shift_L .. Hyper_R
            | 0xff7e // Mode_switch
            | 0xfe03 // ISO_Level3_Shift
            | 0xfe08 // ISO_Next_Group
            | 0xfe0a // ISO_Prev_Group
    )
}

/// First command whose chord matches `vk` and the exact modifier state. The
/// same rule the Windows host applies to its two shortcut tables.
fn hotkey_command(
    hotkeys: &[(Hotkey, u32)],
    vk: u16,
    modifiers: HotkeyModifiers,
) -> Option<u32> {
    hotkeys
        .iter()
        .find(|(hotkey, _)| hotkey.vk == vk && hotkey.modifiers == modifiers)
        .map(|(_, command)| *command)
}

// ---------------------------------------------------------------------------
// XDND (drop target)
// ---------------------------------------------------------------------------

/// Atoms used by the XDND protocol in both directions: the drop-target half
/// and the drag-source half (`start_drag`/`run_drag`).
struct XdndAtoms {
    aware: Atom,
    enter: Atom,
    position: Atom,
    status: Atom,
    leave: Atom,
    drop: Atom,
    finished: Atom,
    selection: Atom,
    action_copy: Atom,
    action_move: Atom,
    action_link: Atom,
    type_list: Atom,
    uri_list: Atom,
    text_plain: Atom,
    utf8_plain: Atom,
    targets: Atom,
}

impl XdndAtoms {
    fn new(conn: &RustConnection) -> io::Result<Self> {
        Ok(Self {
            aware: intern(conn, b"XdndAware")?,
            enter: intern(conn, b"XdndEnter")?,
            position: intern(conn, b"XdndPosition")?,
            status: intern(conn, b"XdndStatus")?,
            leave: intern(conn, b"XdndLeave")?,
            drop: intern(conn, b"XdndDrop")?,
            finished: intern(conn, b"XdndFinished")?,
            selection: intern(conn, b"XdndSelection")?,
            action_copy: intern(conn, b"XdndActionCopy")?,
            action_move: intern(conn, b"XdndActionMove")?,
            action_link: intern(conn, b"XdndActionLink")?,
            type_list: intern(conn, b"XdndTypeList")?,
            uri_list: intern(conn, b"text/uri-list")?,
            text_plain: intern(conn, b"text/plain")?,
            utf8_plain: intern(conn, b"text/plain;charset=utf-8")?,
            targets: intern(conn, b"TARGETS")?,
        })
    }
}

/// Encode a URI path component: keep RFC 3986 unreserved characters and `/`,
/// percent-encode every other byte (`%20` for a space, UTF-8 for non-ASCII).
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The `text/uri-list` payload for a file drag (one `file://` URI per line).
fn build_uri_list(data: &DragData) -> String {
    match data {
        DragData::Files(paths) => {
            let mut out = String::new();
            for path in paths {
                out.push_str("file://");
                out.push_str(&percent_encode(&path.to_string_lossy()));
                out.push_str("\r\n");
            }
            out
        }
        DragData::Text(text) => text.clone(),
    }
}

/// State of a drag this window is the *source* of (XDND source half).
struct DragOut {
    /// Whether the payload is a file list (`text/uri-list`) rather than text.
    uses_uri: bool,
    /// The encoded `text/uri-list` payload (file drags).
    uri_list: String,
    /// The plain-text payload.
    text: String,
    target: Option<Window>,
    accepted: bool,
    action: DropEffect,
}

/// Decode `%XX` escapes in a URI path (UTF-8). Invalid escapes are kept
/// literally.
fn percent_decode(text: &str) -> String {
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
fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:")?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let path = if rest.starts_with('/') {
        rest
    } else {
        &rest[rest.find('/')?..]
    };
    Some(PathBuf::from(percent_decode(path)))
}

/// Turn an XDND `text/uri-list` payload into file paths, or a `text/plain`
/// payload into text. Lines starting with `#` are comments; non-`file:` URIs
/// are kept as text.
fn parse_drop_text(text: &str, prefer_files: bool) -> DragData {
    let mut files = Vec::new();
    let mut other = String::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match file_uri_path(line) {
            Some(path) => files.push(path),
            None => {
                if !other.is_empty() {
                    other.push('\n');
                }
                other.push_str(line);
            }
        }
    }
    if prefer_files && !files.is_empty() {
        DragData::Files(files)
    } else if !other.is_empty() {
        DragData::Text(other)
    } else {
        DragData::Files(files)
    }
}

/// XDND packs a point into one 32-bit word: x in the high half, y in the low.
fn unpack_coords(packed: u32) -> (i16, i16) {
    ((packed >> 16) as u16 as i16, (packed & 0xffff) as u16 as i16)
}

fn pack_coords(x: i16, y: i16) -> u32 {
    ((x as u16 as u32) << 16) | (y as u16 as u32)
}

/// A message icon becomes the notification urgency: errors are critical,
/// everything else is normal.
fn urgency_for(icon: MessageIcon) -> Urgency {
    match icon {
        MessageIcon::Error => Urgency::Critical,
        _ => Urgency::Normal,
    }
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
        let seg = conn.generate_id().ok()?;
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
        let buffer = Self {
            seg,
            shmid,
            ptr: ptr as *mut u8,
        };
        // A server can advertise MIT-SHM yet reject this client's segment
        // (e.g. a TCP connection or a different IPC namespace). Check once
        // at allocation so a rejected attach falls back to PutImage.
        conn.shm_attach(seg, shmid as u32, true).ok()?.check().ok()?;
        Some(buffer)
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

/// The hover/focus tooltip: the target the `Ui` reported, the dwell and
/// auto-hide deadlines, and the mapped popup.
#[derive(Default)]
struct TooltipState {
    target: Option<TipTarget>,
    due: Option<Instant>,
    hide_at: Option<Instant>,
    window: Option<tooltip::TipWindow>,
    visible: bool,
}

struct TipTarget {
    text: String,
    widget: Rect,
    item: Option<usize>,
    anchor: TooltipAnchor,
}

/// A key the engine is deciding on; dispatched locally if it reports the
/// key as unconsumed.
struct PendingKey {
    key: KeyEvent,
    keysym: u32,
    keycode: u8,
}

/// User input (and the WM close request) that a modal dialog blocks on its
/// owner. Structure/expose/focus events still flow so the owner repaints.
fn is_owner_input(event: &Event) -> bool {
    matches!(
        event,
        Event::ButtonPress(_)
            | Event::ButtonRelease(_)
            | Event::MotionNotify(_)
            | Event::EnterNotify(_)
            | Event::LeaveNotify(_)
            | Event::KeyPress(_)
            | Event::KeyRelease(_)
            | Event::ClientMessage(_)
    )
}

struct WindowState {
    conn: RustConnection,
    win: Window,
    root: Window,
    gc: Gcontext,
    depth: u8,
    /// The screen's root visual (popup windows paint through it).
    root_visual: u32,
    wm_delete: Atom,
    shm: Option<ShmBuffer>,
    software: SoftwareResources,
    buffer: Vec<u8>,
    upload: Vec<u8>,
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
    window_hotkeys: Vec<(Hotkey, u32)>,
    menu_hotkeys: Vec<(Hotkey, u32)>,
    /// Global registrations and the (keycode, modifier mask) pairs grabbed.
    hotkeys: Vec<(Hotkey, Vec<(u8, u16)>)>,
    hotkey_capture: bool,
    /// Keycodes whose `KeyPress` was consumed by a hotkey or capture, so the
    /// matching `KeyRelease` is not forwarded to the page.
    consumed_keys: HashSet<u8>,
    xdnd: XdndAtoms,
    xdnd_source: Option<Window>,
    xdnd_accepted: bool,
    xdnd_uri: bool,
    xdnd_over: bool,
    xdnd_pos: Point,
    system_drag: bool,
    pending_drag: Option<DragData>,
    drag: Option<DragOut>,
    notifications: Notifications,
    tray: StatusNotifier,
    /// Read end of the self-pipe the D-Bus threads write when they queue an
    /// event for the UI thread.
    wake_read: UnixStream,
    a11y: A11yBus,
    a11y_dirty: bool,
    a11y_wake_read: UnixStream,
    app_id: Option<String>,
    title: String,
    theme: ThemeSettings,
    dark: bool,
    /// A context/chrome/programmatic menu waiting for the loop to open it.
    pending_menu: Option<MenuRequest>,
    /// A `menu_click` queued from a `Host` callback (delivered after it).
    pending_menu_click: Option<(WidgetId, u32)>,
    /// A popup menu owns the pointer and keyboard right now.
    menu_open: bool,
    /// `dismiss_menu` asked the open popup to close.
    menu_dismiss: bool,
    /// The widget and path of the last menu (source tracking for `menu_click`).
    menu_target: Option<(Option<WidgetId>, MenuSource)>,
    /// Results posted by dialog worker threads, delivered on the UI thread.
    dialogs: DialogQueue,
    /// Modal dialogs currently up; the owner's input is dropped meanwhile.
    modal_dialogs: u32,
    /// Next [`DialogId`]; starts at 1 so ids are never 0.
    next_dialog_id: u32,
    /// Direct IBus input method (P5j).
    ibus: Ibus,
    /// The focused widget accepts IME text; the Ui reports this on focus.
    ime_active: bool,
    /// Keys waiting for the engine's `ProcessKeyEvent` answer, in order.
    ibus_pending: VecDeque<PendingKey>,
    /// Hover/focus tooltip popup.
    tooltip: TooltipState,
    /// Alt was pressed and no other key followed; its release turns the
    /// access-key underlines on.
    alt_tap_pending: bool,
    /// The access-key underlines are showing (an Alt tap turned them on).
    alt_underlines: bool,
}

impl WindowState {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }    fn full(&self) -> Rect {
        Rect::from_size(self.size)
    }

    fn invalidate(&mut self, rect: Rect) {
        if let Some(rect) = rect.intersect(self.full()) {
            if !rect.is_empty() {
                crate::platform::linux_common::invalidate(&mut self.dirty, rect, self.size);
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
        self.update_ibus_cursor();
    }

    fn next_deadline(&self) -> Option<Instant> {
        [
            self.animation.map(|(at, _)| at),
            self.caret_next,
            self.tooltip.due,
            self.tooltip.hide_at,
        ]
        .into_iter()
        .flatten()
        .min()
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
        if let Some(due) = self.tooltip.due {
            if now >= due {
                self.show_tooltip();
            }
        }
        if let Some(at) = self.tooltip.hide_at {
            if now >= at {
                self.hide_tooltip_now();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Tooltips (hover/focus dwell, auto-hide, popup)
    // -----------------------------------------------------------------------

    /// The `Ui` reported a tooltip target (or none). Mirrors the Windows
    /// dwell: the same target keeps an armed tip and only follows the pointer
    /// until it is shown.
    fn update_tooltip(&mut self, request: Option<TooltipRequest<'_>>) {
        let Some(request) = request else {
            self.tooltip.target = None;
            self.hide_tooltip();
            return;
        };
        if let Some(target) = self.tooltip.target.as_mut() {
            let same_kind = matches!(
                (target.anchor, request.anchor),
                (TooltipAnchor::Pointer(_), TooltipAnchor::Pointer(_))
                    | (TooltipAnchor::Widget(_), TooltipAnchor::Widget(_))
            );
            if target.text == request.text
                && target.widget == request.widget
                && target.item == request.item
                && same_kind
            {
                if !self.tooltip.visible {
                    target.anchor = request.anchor;
                }
                return;
            }
        }
        self.hide_tooltip();
        self.tooltip.target = Some(TipTarget {
            text: request.text.to_string(),
            widget: request.widget,
            item: request.item,
            anchor: request.anchor,
        });
        self.tooltip.due =
            Some(Instant::now() + Duration::from_millis(tooltip::DWELL_MS));
    }

    /// Hide the popup and cancel its timers but keep the target, so moving
    /// inside the same widget does not restart the dwell.
    fn hide_tooltip(&mut self) {
        self.tooltip.due = None;
        self.hide_tooltip_now();
    }

    fn hide_tooltip_now(&mut self) {
        self.tooltip.hide_at = None;
        self.tooltip.visible = false;
        if let Some(window) = self.tooltip.window.take() {
            tooltip::destroy(&self.conn, window.window);
            self.invalidate_all();
        }
    }

    /// The dwell elapsed: size, place, paint and map the popup for the pending
    /// target. Runs from the event loop, never inside a callback.
    fn show_tooltip(&mut self) {
        self.tooltip.due = None;
        let Some((text, anchor)) = self
            .tooltip
            .target
            .as_ref()
            .map(|target| (target.text.clone(), target.anchor))
        else {
            return;
        };
        self.hide_tooltip_now();
        let origin = self
            .conn
            .translate_coordinates(self.win, self.root, 0, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| (reply.dst_x as i32, reply.dst_y as i32))
            .unwrap_or((0, 0));
        let screen = self
            .conn
            .setup()
            .roots
            .iter()
            .find(|screen| screen.root == self.root)
            .map(|screen| {
                (
                    screen.width_in_pixels as i32,
                    screen.height_in_pixels as i32,
                )
            })
            .unwrap_or((1280, 800));
        let owner = self.full();
        let scale = self.scale();
        let dpi = self.dpi;
        let window = tooltip::show(
            &self.conn,
            self.root,
            self.depth,
            self.root_visual,
            self.gc,
            &mut self.software,
            &self.painter,
            scale,
            dpi,
            &text,
            anchor,
            origin,
            owner,
            screen,
        );
        self.tooltip.visible = window.is_some();
        self.tooltip.window = window;
        if self.tooltip.visible {
            self.tooltip.hide_at =
                Some(Instant::now() + Duration::from_millis(tooltip::HIDE_AFTER_MS));
        }
    }

    /// Drain the self-pipe the D-Bus threads write when they queue an event.
    fn drain_wake(&mut self) {
        let mut buffer = [0u8; 64];
        while let Ok(read) = self.wake_read.read(&mut buffer) {
            if read == 0 {
                break;
            }
        }
    }

    /// Deliver queued tray actions on the UI thread, outside every callback.
    fn dispatch_tray_events(&mut self) {
        self.drain_wake();
        for event in self.tray.drain() {
            let _ = self.with_host(|host, window| host.tray_event(event, window));
        }
    }

    /// Deliver dialog results queued by worker threads. The pipe was already
    /// drained by [`WindowState::dispatch_tray_events`].
    fn dispatch_dialog_results(&mut self) {
        for done in self.dialogs.drain() {
            self.finish_dialog(done);
        }
    }

    /// Whether the engine should see the focused field's keys.
    fn ime_routes(&self) -> bool {
        self.ime_active && self.ibus.routes()
    }

    /// Point the input method at the window or release it, following the Ui's
    /// focus report. Runs outside callbacks and on focus changes.
    fn sync_ibus_focus(&mut self) {
        if self.ime_active && self.ibus.ready() {
            if !self.ibus.focused() {
                self.ibus.set_focused(true);
                let _ = self.ibus.send(IbusCommand::FocusIn);
                self.send_ibus_surrounding();
                self.update_ibus_cursor();
            }
        } else if self.ibus.focused() {
            self.ibus.set_focused(false);
            let _ = self.ibus.send(IbusCommand::FocusOut);
            let _ = self.ibus.send(IbusCommand::Reset);
        }
    }

    fn set_ime_active(&mut self, active: bool) {
        self.ime_active = active;
        self.sync_ibus_focus();
    }

    /// Send the focused editor's text/selection (an IBus engine that corrects
    /// surrounding text needs it).
    fn send_ibus_surrounding(&mut self) {
        if !self.ibus.ready() {
            return;
        }
        let Some((text, cursor, anchor)) =
            self.with_host(|host, _| host.ime_surrounding()).flatten()
        else {
            return;
        };
        let _ = self.ibus.send(IbusCommand::Surrounding {
            text,
            cursor,
            anchor,
        });
    }

    /// Tell the engine where the composition/candidate window belongs: the
    /// caret rectangle in root pixels.
    fn update_ibus_cursor(&mut self) {
        if !self.ibus.focused() {
            return;
        }
        let Some(rect) = self.caret else {
            return;
        };
        let origin = self
            .conn
            .translate_coordinates(self.win, self.root, 0, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| (reply.dst_x as f32, reply.dst_y as f32))
            .unwrap_or((0.0, 0.0));
        let scale = self.scale();
        let x = (origin.0 + rect.left * scale).round() as i32;
        let y = (origin.1 + rect.top * scale).round() as i32;
        let w = (rect.width() * scale).round().max(1.0) as i32;
        let h = (rect.height() * scale).round().max(1.0) as i32;
        let _ = self.ibus.send(IbusCommand::Cursor { x, y, w, h });
    }

    /// Deliver IBus signals on the UI thread, outside callbacks.
    fn dispatch_ibus(&mut self) {
        for event in self.ibus.drain() {
            match event {
                IbusEvent::Ready => {
                    self.ibus.set_ready(true);
                    self.sync_ibus_focus();
                }
                IbusEvent::Unavailable => self.ibus.set_ready(false),
                IbusEvent::Key { consumed } => {
                    let Some(pending) = self.ibus_pending.pop_front() else {
                        continue;
                    };
                    if consumed {
                        self.consumed_keys.insert(pending.keycode);
                    } else {
                        self.consumed_keys.remove(&pending.keycode);
                        self.dispatch_key_local(pending.key, pending.keysym);
                    }
                }
                IbusEvent::Commit(text) => {
                    let _ = self.with_host(|host, window| host.ime_commit(&text, window));
                    self.send_ibus_surrounding();
                }
                IbusEvent::Preedit {
                    text,
                    cursor,
                    visible,
                } => {
                    let (text, cursor) = if visible {
                        (text, cursor)
                    } else {
                        (String::new(), 0)
                    };
                    let _ = self
                        .with_host(|host, window| host.ime_compose(&text, cursor, window));
                }
                IbusEvent::DeleteSurrounding { offset, nchars } => {
                    let _ = self.with_host(|host, window| {
                        host.ime_delete_surrounding(offset, nchars as usize, window)
                    });
                }
                IbusEvent::RequireSurrounding => self.send_ibus_surrounding(),
                IbusEvent::Enabled(enabled) => {
                    self.ibus.set_engine(enabled);
                    self.sync_ibus_focus();
                }
            }
        }
    }

    /// Dispatch a key locally (the engine did not consume it). Mirrors the
    /// tail of [`WindowState::key_press`]: the key, then its character.
    fn dispatch_key_local(&mut self, key: KeyEvent, keysym: u32) {
        self.dispatch(UiEvent::Key(key));
        if !key.ctrl && !key.alt {
            if let Some(ch) = keysym_char(keysym) {
                if !ch.is_control() {
                    self.dispatch(UiEvent::Char(ch));
                }
            }
        }
    }

    fn finish_dialog(&mut self, done: dialog::DialogDone) {
        if done.modal {
            // The owner takes input again. The dialog window still owns the
            // keyboard until it is gone; the WM gives it back on unmap.
            self.modal_dialogs = self.modal_dialogs.saturating_sub(1);
        }
        // The dialog window overlapped client pixels; X11 does not report
        // the exposure itself reliably across connections.
        self.invalidate_all();
        let _ = self.with_host(|host, window| {
            host.dialog_finished(done.id, done.result, window)
        });
    }

    /// Rebuild the AT-SPI tree from a fresh `Host::a11y_nodes` snapshot. Runs
    /// outside callbacks because it borrows the host.
    fn refresh_a11y(&mut self) {
        if !self.a11y_dirty || !self.a11y.active() {
            return;
        }
        self.a11y_dirty = false;
        let Some(nodes) = self.with_host(|host, _| host.a11y_nodes()) else {
            return;
        };
        let origin = self
            .conn
            .translate_coordinates(self.win, self.root, 0, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| (reply.dst_x as f64, reply.dst_y as f64))
            .unwrap_or((0.0, 0.0));
        let scale = self.scale() as f64;
        let size = (self.size.width as f64, self.size.height as f64);
        let title = self.title.clone();
        self.a11y.refresh(nodes, scale, origin, size, title);
    }

    /// Deliver queued AT-SPI actions on the UI thread.
    fn dispatch_a11y_actions(&mut self) {
        let mut buffer = [0u8; 64];
        while let Ok(read) = self.a11y_wake_read.read(&mut buffer) {
            if read == 0 {
                break;
            }
        }
        for action in self.a11y.drain() {
            let _ = self.with_host(|host, window| host.a11y_action(action, window));
        }
    }

    // -----------------------------------------------------------------------
    // Hotkeys (window shortcuts, XGrabKey globals, capture)
    // -----------------------------------------------------------------------

    /// Command of the first registered chord matching this key press. The
    /// application's window shortcuts win over the menu bar's accelerators.
    fn window_hotkey_command(&self, vk: u16, modifiers: HotkeyModifiers) -> Option<u32> {
        hotkey_command(&self.window_hotkeys, vk, modifiers)
            .or_else(|| hotkey_command(&self.menu_hotkeys, vk, modifiers))
    }

    /// The global registration matching this chord, if any.
    fn global_hotkey(&self, vk: u16, modifiers: HotkeyModifiers) -> Option<Hotkey> {
        self.hotkeys
            .iter()
            .find(|(hotkey, _)| hotkey.vk == vk && hotkey.modifiers == modifiers)
            .map(|(hotkey, _)| *hotkey)
    }

    fn dispatch_hotkey(&mut self, hotkey: Hotkey) {
        let _ = self.with_host(|host, window| host.hotkey(hotkey, window));
    }

    fn dispatch_menu_bar_command(&mut self, command: u32) {
        if command == 0 {
            return;
        }
        let mut command = command;
        let handled = self.with_host(|host, window| {
            matches!(
                host.menu_event(
                    &mut MenuEvent::Selected {
                        widget: None,
                        source: MenuSource::MenuBar,
                        command: &mut command,
                    },
                    window,
                ),
                MenuDecision::Handled
            )
        });
        if handled == Some(true) {
            return;
        }
        let _ = self.with_host(|host, window| host.menu_bar_command(command, window));
    }

    fn begin_hotkey_capture(&mut self) {
        self.hotkey_capture = true;
    }

    fn cancel_hotkey_capture(&mut self) {
        if self.hotkey_capture {
            self.finish_hotkey_capture(None);
        }
    }

    fn capture_hotkey(&mut self, keysym: u32, vk: u16, modifiers: HotkeyModifiers) {
        if is_modifier_keysym(keysym) {
            // Keep waiting for the actual key.
            return;
        }
        if vk == 0x1B {
            self.finish_hotkey_capture(None);
            return;
        }
        let hotkey = Hotkey::from_vk(modifiers, vk);
        if hotkey.is_global_safe() {
            self.finish_hotkey_capture(Some(hotkey));
        }
        // A bare printable key is not a valid shortcut; keep capturing.
    }

    fn finish_hotkey_capture(&mut self, hotkey: Option<Hotkey>) {
        self.hotkey_capture = false;
        let _ = self.with_host(|host, window| host.hotkey_captured(hotkey, window));
    }

    /// Register a system-wide grab. `false` when the key has no keycode in the
    /// current map or another client already owns the chord (`BadAccess`).
    fn grab_hotkey(&mut self, hotkey: Hotkey) -> bool {
        if self.hotkeys.iter().any(|(registered, _)| *registered == hotkey) {
            return true;
        }
        let keycodes = self.keymap.keycodes_for_vk(hotkey.vk);
        if keycodes.is_empty() {
            return false;
        }
        let base = hotkey_grab_mask(hotkey.modifiers);
        let lock = u16::from(ModMask::LOCK);
        let num = u16::from(ModMask::M2);
        let mut grabbed = Vec::new();
        for keycode in keycodes {
            for extra in [0u16, lock, num, lock | num] {
                let mask = base | extra;
                let result = self
                    .conn
                    .grab_key(
                        false,
                        self.win,
                        ModMask::from(mask),
                        keycode,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )
                    .map(|cookie| cookie.check());
                match result {
                    Ok(Ok(())) => grabbed.push((keycode, mask)),
                    _ => {
                        for (code, mask) in grabbed.drain(..) {
                            let _ = self.conn.ungrab_key(
                                code,
                                self.win,
                                ModMask::from(mask),
                            );
                        }
                        let _ = self.conn.flush();
                        return false;
                    }
                }
            }
        }
        let _ = self.conn.flush();
        self.hotkeys.push((hotkey, grabbed));
        true
    }

    fn ungrab_hotkey(&mut self, hotkey: Hotkey) -> bool {
        let Some(position) = self
            .hotkeys
            .iter()
            .position(|(registered, _)| *registered == hotkey)
        else {
            return false;
        };
        let (_, grabs) = self.hotkeys.remove(position);
        for (code, mask) in grabs {
            let _ = self
                .conn
                .ungrab_key(code, self.win, ModMask::from(mask));
        }
        let _ = self.conn.flush();
        true
    }

    /// Re-grab every global hotkey after a keyboard remap (the keycodes are
    /// live indices into the new map).
    fn refresh_hotkeys(&mut self) {
        let old = std::mem::take(&mut self.hotkeys);
        for (_, grabs) in &old {
            for &(code, mask) in grabs {
                let _ = self.conn.ungrab_key(code, self.win, ModMask::from(mask));
            }
        }
        for (hotkey, _) in old {
            let _ = self.grab_hotkey(hotkey);
        }
    }

    // -----------------------------------------------------------------------
    // XDND drop target
    // -----------------------------------------------------------------------

    fn client_message(&mut self, message: ClientMessageEvent) {
        if message.format != 32 {
            return;
        }
        let data = message.data.as_data32();
        if message.type_ == self.xdnd.enter {
            self.xdnd_enter(data);
            return;
        }
        if message.type_ == self.xdnd.position {
            self.xdnd_position(data);
            return;
        }
        if message.type_ == self.xdnd.leave {
            self.xdnd_leave(data);
            return;
        }
        if message.type_ == self.xdnd.drop {
            self.xdnd_drop(data);
            return;
        }
        if data[0] == self.wm_delete {
            let close = self
                .with_host(|host, window| host.close_requested(CloseReason::User, window))
                .unwrap_or(true);
            if close {
                self.running = false;
            }
        }
    }

    fn xdnd_types(&self, source: Window, data: [u32; 5]) -> Vec<Atom> {
        if data[1] & 1 == 0 {
            return data[2..5].iter().copied().filter(|atom| *atom != 0).collect();
        }
        self.conn
            .get_property(
                true,
                source,
                self.xdnd.type_list,
                AtomEnum::ATOM,
                0,
                32,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32().map(|values| values.collect()))
            .unwrap_or_default()
    }

    fn xdnd_enter(&mut self, data: [u32; 5]) {
        let source = data[0] as Window;
        let types = self.xdnd_types(source, data);
        let uri = types.contains(&self.xdnd.uri_list);
        let text = types
            .iter()
            .any(|atom| *atom == self.xdnd.text_plain || *atom == self.xdnd.utf8_plain);
        self.xdnd_source = Some(source);
        self.xdnd_accepted = uri || text;
        self.xdnd_uri = uri;
        self.xdnd_over = false;
        self.send_xdnd_status(source, self.xdnd_accepted, None, DropEffect::Copy);
    }

    fn xdnd_position(&mut self, data: [u32; 5]) {
        let source = data[0] as Window;
        if self.xdnd_source != Some(source) || !self.xdnd_accepted {
            self.send_xdnd_status(source, false, None, DropEffect::None);
            return;
        }
        let (root_x, root_y) = unpack_coords(data[2]);
        let pos = self.client_point(root_x, root_y);
        self.xdnd_pos = pos;
        let payload = self.xdnd_payload_hint();
        let effect = if self.xdnd_over {
            self.with_host(|host, window| host.drag_over(&payload, pos, window))
        } else {
            self.xdnd_over = true;
            self.with_host(|host, window| host.drag_enter(&payload, pos, window))
        }
        .unwrap_or(DropEffect::None);
        let effect = if effect.accepted() {
            effect
        } else {
            DropEffect::Copy
        };
        self.send_xdnd_status(source, true, Some((root_x, root_y)), effect);
    }

    fn xdnd_leave(&mut self, data: [u32; 5]) {
        if self.xdnd_source == Some(data[0] as Window) {
            let _ = self.with_host(|host, window| host.drag_leave(window));
            self.reset_xdnd();
        }
    }

    fn xdnd_drop(&mut self, data: [u32; 5]) {
        let source = data[0] as Window;
        let time = data[2];
        if self.xdnd_source != Some(source) || !self.xdnd_accepted {
            self.send_xdnd_finished(source, false, DropEffect::None);
            self.reset_xdnd();
            return;
        }
        let target = if self.xdnd_uri {
            self.xdnd.uri_list
        } else {
            self.xdnd.utf8_plain
        };
        let payload = match self.convert_selection(self.xdnd.selection, target, time) {
            Some(text) => parse_drop_text(&text, self.xdnd_uri),
            None => self.xdnd_payload_hint(),
        };
        let pos = self.xdnd_pos;
        let mut effect = self
            .with_host(|host, window| host.drag_drop(payload.clone(), pos, window))
            .unwrap_or(DropEffect::None);
        // A drop on the page background that no widget claimed still reports
        // its files, mirroring `WM_DROPFILES` on Windows.
        if !effect.accepted() {
            if let DragData::Files(paths) = &payload {
                if !paths.is_empty() {
                    let paths: Vec<String> = paths
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect();
                    let _ =
                        self.with_host(|host, window| host.files_dropped(paths, window));
                    effect = DropEffect::Copy;
                }
            }
        }
        self.send_xdnd_finished(source, true, effect);
        self.reset_xdnd();
    }

    fn xdnd_payload_hint(&self) -> DragData {
        if self.xdnd_uri {
            DragData::Files(Vec::new())
        } else {
            DragData::Text(String::new())
        }
    }

    fn reset_xdnd(&mut self) {
        self.xdnd_source = None;
        self.xdnd_accepted = false;
        self.xdnd_uri = false;
        self.xdnd_over = false;
    }

    fn client_point(&self, root_x: i16, root_y: i16) -> Point {
        let origin = self
            .conn
            .translate_coordinates(self.win, self.root, 0, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| (reply.dst_x, reply.dst_y))
            .unwrap_or((0, 0));
        let scale = self.scale();
        Point::new(
            (root_x - origin.0) as f32 / scale,
            (root_y - origin.1) as f32 / scale,
        )
    }

    fn send_xdnd_status(
        &self,
        source: Window,
        accepted: bool,
        root: Option<(i16, i16)>,
        effect: DropEffect,
    ) {
        let mut data = [0u32; 5];
        data[0] = self.win;
        data[1] = u32::from(accepted) | if root.is_some() { 2 } else { 0 };
        if let Some((x, y)) = root {
            data[2] = pack_coords(x, y);
            data[3] = pack_coords(1, 1);
        }
        data[4] = u32::from(self.action_atom(effect));
        self.send_client_message(source, self.xdnd.status, data);
    }

    fn send_xdnd_finished(&self, source: Window, accepted: bool, effect: DropEffect) {
        let mut data = [0u32; 5];
        data[0] = self.win;
        data[1] = u32::from(accepted);
        data[2] = u32::from(self.action_atom(effect));
        self.send_client_message(source, self.xdnd.finished, data);
    }

    fn action_atom(&self, effect: DropEffect) -> Atom {
        match effect {
            DropEffect::Copy => self.xdnd.action_copy,
            DropEffect::Move => self.xdnd.action_move,
            DropEffect::Link => self.xdnd.action_link,
            DropEffect::None => Atom::from(0u32),
        }
    }

    fn send_client_message(&self, destination: Window, kind: Atom, data: [u32; 5]) {
        let event = ClientMessageEvent {
            response_type: CLIENT_MESSAGE_EVENT,
            format: 32,
            sequence: 0,
            window: self.win,
            type_: kind,
            data: ClientMessageData::from(data),
        };
        let _ = self
            .conn
            .send_event(false, destination, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    // -----------------------------------------------------------------------
    // XDND drag source
    // -----------------------------------------------------------------------

    /// Queue a drag (the source half). The modal XDND loop runs from the event
    /// loop after the calling callback returns, so the host is never re-entered.
    fn start_drag(&mut self, data: DragData) -> bool {
        if !self.system_drag || data.is_empty() {
            return false;
        }
        self.pending_drag = Some(data);
        true
    }

    fn run_pending_drag(&mut self) {
        let Some(data) = self.pending_drag.take() else {
            return;
        };
        if !self.system_drag || data.is_empty() {
            return;
        }
        let effect = self.run_drag(data);
        let _ = self.with_host(|host, window| host.drag_finished(effect, window));
    }

    // -----------------------------------------------------------------------
    // Popup menus (D161)
    // -----------------------------------------------------------------------

    /// Deliver one menu lifecycle event to the application hook. The host is
    /// taken out so the hook can call back into the window.
    fn raise_menu_event(&mut self, event: &mut MenuEvent<'_>) -> MenuDecision {
        let Some(mut host) = self.host.take() else {
            return MenuDecision::Pass;
        };
        let decision = {
            let mut window = WindowHandle { state: self };
            host.menu_event(event, &mut window)
        };
        self.host = Some(host);
        decision
    }

    fn dispatch_menu_command(&mut self, widget: WidgetId, command: u32) {
        let Some(mut host) = self.host.take() else {
            return;
        };
        {
            let mut window = WindowHandle { state: self };
            host.menu_command(widget, command, &mut window);
        }
        self.host = Some(host);
    }

    /// Queue a popup. An empty menu requests nothing; a second request before
    /// the loop runs replaces the first.
    fn request_menu(&mut self, request: MenuRequest) {
        if request.menu.is_empty() {
            return;
        }
        self.pending_menu = Some(request);
    }

    /// Deliver a queued `menu_click` after the callback that asked for it.
    fn run_pending_menu_click(&mut self) {
        let Some((widget, command)) = self.pending_menu_click.take() else {
            return;
        };
        let source = self
            .menu_target
            .filter(|(target, _)| *target == Some(widget))
            .map(|(_, source)| source)
            .unwrap_or(MenuSource::Programmatic);
        let mut command = command;
        let handled = self.raise_menu_event(&mut MenuEvent::Selected {
            widget: Some(widget),
            source,
            command: &mut command,
        }) == MenuDecision::Handled;
        self.menu_target = Some((Some(widget), source));
        if !handled {
            self.dispatch_menu_command(widget, command);
        }
    }

    /// Run the queued popup: the lifecycle, the modal loop and the command
    /// replay.
    fn run_pending_menu(&mut self) {
        let Some(mut request) = self.pending_menu.take() else {
            return;
        };
        let widget = request.widget;
        let source = request.source;
        let anchor = request.anchor;
        let opening = self.raise_menu_event(&mut MenuEvent::Opening {
            widget: Some(widget),
            source,
            anchor,
            menu: &mut request.menu,
        });
        if opening == MenuDecision::Handled || request.menu.is_empty() {
            self.raise_menu_event(&mut MenuEvent::Closed {
                widget: Some(widget),
                source,
                command: None,
            });
            return;
        }
        // `Opened` runs before the popup grabs input. The model handed out is
        // the one the popup shows; `edit_open_menu` cannot reach it (the loop
        // below is modal and owns the model).
        {
            let mut menu = std::mem::take(&mut request.menu);
            self.raise_menu_event(&mut MenuEvent::Opened {
                widget: Some(widget),
                source,
                menu: &mut menu,
            });
            request.menu = menu;
        }
        self.menu_open = true;
        self.menu_dismiss = false;
        self.menu_target = Some((Some(widget), source));
        let scale = self.scale();
        let mut deferred = Vec::new();
        let command = menu::show(
            &self.conn,
            self.root,
            self.win,
            self.gc,
            &mut self.software,
            &self.painter,
            scale,
            self.dpi,
            self.depth,
            self.root_visual,
            &self.keymap,
            &request.menu,
            anchor,
            request.avoid,
            &mut self.menu_dismiss,
            &mut deferred,
        );
        self.menu_open = false;
        self.menu_dismiss = false;
        // The popup covered client pixels and consumed the owner's expose
        // events, so nothing queued a repaint for the uncovered area; the
        // deferred events (sizes, focus) are delivered now.
        for event in deferred {
            self.handle(event);
        }
        self.invalidate_all();
        let mut command = command;
        let mut handled = false;
        if let Some(choice) = command.as_mut() {
            handled = self.raise_menu_event(&mut MenuEvent::Selected {
                widget: Some(widget),
                source,
                command: choice,
            }) == MenuDecision::Handled;
        }
        self.raise_menu_event(&mut MenuEvent::Closed {
            widget: Some(widget),
            source,
            command,
        });
        if let Some(command) = command
            && !handled
        {
            self.dispatch_menu_command(widget, command);
        }
    }

    fn run_drag(&mut self, data: DragData) -> DropEffect {
        let uses_uri = matches!(data, DragData::Files(_));
        self.drag = Some(DragOut {
            uses_uri,
            uri_list: build_uri_list(&data),
            text: data.as_text().unwrap_or_default().to_string(),
            target: None,
            accepted: false,
            action: DropEffect::Copy,
        });
        let types = self.drag_types();
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            self.win,
            self.xdnd.type_list,
            AtomEnum::ATOM,
            &types,
        );
        let _ = self
            .conn
            .set_selection_owner(self.win, self.xdnd.selection, 0u32);
        let _ = self.conn.flush();
        let mask = EventMask::POINTER_MOTION
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::KEY_PRESS;
        let grabbed = self
            .conn
            .grab_pointer(
                false,
                self.win,
                mask,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                0u32,
                0u32,
                0u32,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.status == GrabStatus::SUCCESS)
            .unwrap_or(false);
        if !grabbed {
            self.end_drag_source();
            return DropEffect::None;
        }
        if let Some(pointer) = self
            .conn
            .query_pointer(self.root)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        {
            // A drag without a held button would wait for a release that
            // never comes (`start_drag` is normally queued from the press).
            if !pointer.mask.contains(KeyButMask::BUTTON1) {
                self.end_drag_source();
                return DropEffect::None;
            }
            self.drag_motion(pointer.root_x, pointer.root_y);
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut effect = DropEffect::None;
        while Instant::now() < deadline {
            let Some(event) = self.wait_event(20) else {
                continue;
            };
            match event {
                Event::MotionNotify(motion) => self.drag_motion(motion.root_x, motion.root_y),
                Event::ButtonRelease(_) => {
                    let target = self.drag.as_ref().and_then(|drag| drag.target);
                    if let Some(target) = target {
                        let accepted = self
                            .drag
                            .as_ref()
                            .map(|drag| drag.accepted)
                            .unwrap_or(false);
                        if accepted {
                            self.send_xdnd_drop(target);
                            effect = self.wait_drag_finished(target);
                        } else {
                            self.send_xdnd_leave(target);
                        }
                    }
                    break;
                }
                Event::KeyPress(key) => {
                    if self.keymap.keysym(key.detail, false, false) == 0xff1b {
                        break;
                    }
                }
                Event::SelectionRequest(request) => self.selection_request(request),
                Event::ClientMessage(message) if message.format == 32 => {
                    let data = message.data.as_data32();
                    if message.type_ == self.xdnd.status {
                        self.drag_status(data);
                    }
                }
                _ => {}
            }
        }
        // A target that saw no drop (Esc, timeout) is told the drag left.
        if let Some(target) = self.drag.as_ref().and_then(|drag| drag.target) {
            self.send_xdnd_leave(target);
        }
        self.end_drag_source();
        // Events were consumed while the modal loop ran; repaint when it ends.
        self.invalidate_all();
        effect
    }

    fn wait_event(&mut self, timeout_ms: i32) -> Option<Event> {
        if let Ok(Some(event)) = self.conn.poll_for_event() {
            return Some(event);
        }
        let fd = self.conn.stream().as_raw_fd();
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut poll, 1, timeout_ms) } <= 0 {
            return None;
        }
        self.conn.poll_for_event().ok().flatten()
    }

    fn drag_types(&self) -> Vec<Atom> {
        match self.drag.as_ref() {
            Some(drag) if drag.uses_uri => vec![self.xdnd.uri_list],
            _ => vec![self.xdnd.utf8_plain, self.xdnd.text_plain],
        }
    }

    fn drag_motion(&mut self, root_x: i16, root_y: i16) {
        let target = self.window_at().filter(|window| *window != self.win);
        let previous = self.drag.as_ref().and_then(|drag| drag.target);
        if target != previous {
            if let Some(window) = previous {
                self.send_xdnd_leave(window);
            }
            if let Some(window) = target {
                self.send_xdnd_enter(window);
            }
            if let Some(drag) = self.drag.as_mut() {
                drag.target = target;
                drag.accepted = false;
                drag.action = DropEffect::Copy;
            }
        }
        if target.is_some() {
            self.send_xdnd_position(root_x, root_y);
        }
    }

    /// The deepest window under the pointer that advertises `XdndAware`.
    /// Frames are reparented and usually lack the property, so the descent
    /// walks from the root down and then back up until one accepts.
    fn window_at(&self) -> Option<Window> {
        let mut path = Vec::new();
        let mut current = self.root;
        for _ in 0..32 {
            let reply = self
                .conn
                .query_pointer(current)
                .ok()
                .and_then(|cookie| cookie.reply().ok())?;
            if reply.child == 0 {
                break;
            }
            path.push(reply.child);
            current = reply.child;
        }
        for window in path.iter().rev() {
            if self.has_xdnd_aware(*window) {
                return Some(*window);
            }
        }
        None
    }

    fn has_xdnd_aware(&self, window: Window) -> bool {
        self.conn
            .get_property(false, window, self.xdnd.aware, AtomEnum::ATOM, 0, 1)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.format == 32 && !reply.value.is_empty())
            .unwrap_or(false)
    }

    fn send_xdnd_enter(&self, target: Window) {
        let types = self.drag_types();
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            self.win,
            self.xdnd.type_list,
            AtomEnum::ATOM,
            &types,
        );
        let mut data = [0u32; 5];
        data[0] = self.win;
        data[1] = 5 << 24;
        for (slot, atom) in data[2..5].iter_mut().zip(types.iter()) {
            *slot = u32::from(*atom);
        }
        self.send_client_message(target, self.xdnd.enter, data);
    }

    fn send_xdnd_leave(&self, target: Window) {
        let mut data = [0u32; 5];
        data[0] = self.win;
        self.send_client_message(target, self.xdnd.leave, data);
    }

    fn send_xdnd_position(&self, root_x: i16, root_y: i16) {
        let Some(target) = self.drag.as_ref().and_then(|drag| drag.target) else {
            return;
        };
        let action = self
            .drag
            .as_ref()
            .map(|drag| if drag.accepted { drag.action } else { DropEffect::Copy })
            .unwrap_or(DropEffect::Copy);
        let mut data = [0u32; 5];
        data[0] = self.win;
        data[2] = pack_coords(root_x, root_y);
        data[4] = u32::from(self.action_atom(action));
        self.send_client_message(target, self.xdnd.position, data);
    }

    fn send_xdnd_drop(&self, target: Window) {
        let mut data = [0u32; 5];
        data[0] = self.win;
        self.send_client_message(target, self.xdnd.drop, data);
    }

    fn drag_status(&mut self, data: [u32; 5]) {
        let action = self.effect_from_atom(data[4]);
        if let Some(drag) = self.drag.as_mut() {
            if drag.target == Some(data[0] as Window) {
                drag.accepted = data[1] & 1 != 0;
                drag.action = action;
            }
        }
    }

    fn wait_drag_finished(&mut self, target: Window) -> DropEffect {
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            let Some(event) = self.wait_event(20) else {
                continue;
            };
            match event {
                Event::ClientMessage(message) if message.format == 32 => {
                    let data = message.data.as_data32();
                    if message.type_ == self.xdnd.finished && data[0] == target {
                        if let Some(drag) = self.drag.as_mut() {
                            drag.target = None;
                        }
                        return if data[1] & 1 != 0 {
                            self.effect_from_atom(data[2])
                        } else {
                            DropEffect::None
                        };
                    }
                }
                Event::SelectionRequest(request) => self.selection_request(request),
                _ => {}
            }
        }
        DropEffect::None
    }

    fn effect_from_atom(&self, atom: u32) -> DropEffect {
        if atom == 0 {
            DropEffect::None
        } else if atom == u32::from(self.xdnd.action_copy) {
            DropEffect::Copy
        } else if atom == u32::from(self.xdnd.action_move) {
            DropEffect::Move
        } else if atom == u32::from(self.xdnd.action_link) {
            DropEffect::Link
        } else {
            DropEffect::None
        }
    }

    fn end_drag_source(&mut self) {
        let _ = self.conn.ungrab_pointer(0u32);
        let _ = self
            .conn
            .set_selection_owner(Window::from(0u32), self.xdnd.selection, 0u32);
        let _ = self.conn.flush();
        self.drag = None;
    }

    fn paint(&mut self) -> io::Result<()> {
        if self.dirty.is_empty() {
            return Ok(());
        }
        let mut dirty = std::mem::take(&mut self.dirty);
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
        dirty.clear();
        self.dirty = dirty;
        if caret != self.caret {
            self.set_caret_rect(caret);
        }
        Ok(())
    }

    fn present(&mut self, dirty: &[Rect]) -> io::Result<()> {
        let scale = self.scale();
        let rects = dirty
            .iter()
            .filter_map(|rect| {
                let px = rect.to_px(scale);
                let left = px.left.clamp(0, self.pixels_w as i32) as i16;
                let top = px.top.clamp(0, self.pixels_h as i32) as i16;
                let right = px.right.clamp(0, self.pixels_w as i32) as i16;
                let bottom = px.bottom.clamp(0, self.pixels_h as i32) as i16;
                (right > left && bottom > top)
                    .then_some((left, top, (right - left) as u16, (bottom - top) as u16))
            });
        let full_w = self.pixels_w;
        let full_h = self.pixels_h;
        if let Some(shm) = self.shm.as_mut() {
            for (x, y, w, h) in rects {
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
                self.conn.shm_put_image(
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
                ).map_err(io_other)?;
            }
        } else {
            use x11rb::connection::RequestConnection;
            // Leave room for the PutImage header and BIG-REQUESTS length.
            let budget = self.conn.maximum_request_bytes().saturating_sub(28);
            let stride = full_w as usize * 4;
            for (x, y, w, h) in rects {
                let row_bytes = w as usize * 4;
                let rows = (budget / row_bytes).max(1);
                for start in (0..h as usize).step_by(rows) {
                    let count = rows.min(h as usize - start);
                    let top = y as usize + start;
                    let data = if w == full_w {
                        &self.buffer[top * stride..(top + count) * stride]
                    } else {
                        self.upload.clear();
                        for row in top..top + count {
                            let src = row * stride + x as usize * 4;
                            self.upload.extend_from_slice(&self.buffer[src..src + row_bytes]);
                        }
                        &self.upload[..]
                    };
                    self.conn.put_image(
                        ImageFormat::Z_PIXMAP, self.win, self.gc, w, count as u16,
                        x, top as i16, 0, self.depth, data,
                    ).map_err(io_other)?;
                }
            }
        }
        self.conn.flush().map_err(io_other)
    }

    fn handle(&mut self, event: Event) {
        // A modal dialog owns the application: the owner keeps painting and
        // its timers run, but user input (and the close request) waits until
        // the dialog reports back. Not every WM enforces `_NET_WM_STATE_MODAL`,
        // so the host enforces it itself.
        if self.modal_dialogs > 0 && is_owner_input(&event) {
            return;
        }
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
            Event::ClientMessage(message) => self.client_message(message),
            // Only the owner window ending stops the loop: popup menus create
            // and destroy their own windows, and their DestroyNotify must not
            // end the application.
            Event::DestroyNotify(destroy) => {
                if destroy.window == self.win {
                    self.running = false;
                }
            }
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
                self.sync_ibus_focus();
                let _ = self.with_host(|host, window| host.activated(true, window));
            }
            Event::FocusOut(_) => {
                self.active = false;
                self.alt_tap_pending = false;
                if std::mem::take(&mut self.alt_underlines) {
                    self.dispatch(UiEvent::Alt(false));
                }
                self.hide_tooltip();
                if self.ibus.focused() {
                    self.ibus.set_focused(false);
                    let _ = self.ibus.send(IbusCommand::FocusOut);
                    let _ = self.ibus.send(IbusCommand::Reset);
                }
                if self.hotkey_capture {
                    self.finish_hotkey_capture(None);
                }
                let _ = self.with_host(|host, window| host.activated(false, window));
            }
            Event::MappingNotify(_) => {
                self.keymap.refresh(&self.conn);
                self.refresh_hotkeys();
            }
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
        self.alt_tap_pending = false;
        if std::mem::take(&mut self.alt_underlines) {
            self.dispatch(UiEvent::Alt(false));
        }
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
        let vk = code.to_vk().unwrap_or(0);
        // Hotkeys are physical keys: match the virtual-key code of the
        // unshifted level so `Ctrl+Shift+1` still means VK_1.
        let level0 = self.keymap.keysym(event.detail, false, false);
        let match_vk = keysym_key(level0).and_then(KeyCode::to_vk).unwrap_or(vk);
        let modifiers = hotkey_modifiers(event.state);
        self.consumed_keys.remove(&event.detail);
        if self.hotkey_capture {
            if !repeat {
                self.capture_hotkey(keysym, match_vk, modifiers);
            }
            self.consumed_keys.insert(event.detail);
            return;
        }
        if !repeat {
            if let Some(hotkey) = self.global_hotkey(match_vk, modifiers) {
                self.dispatch_hotkey(hotkey);
                self.consumed_keys.insert(event.detail);
                return;
            }
            if let Some(command) = self.window_hotkey_command(match_vk, modifiers) {
                self.dispatch_menu_bar_command(command);
                self.consumed_keys.insert(event.detail);
                return;
            }
        }
        // Alt tap bookkeeping (the Windows WM_SYSKEY* rule): a bare Alt press
        // arms the underlines, any other key means it was a chord modifier and
        // also ends the underline mode.
        if keysym == 0xffe9 || keysym == 0xffea {
            if !repeat {
                self.alt_tap_pending = true;
            }
        } else {
            self.alt_tap_pending = false;
            if std::mem::take(&mut self.alt_underlines) {
                self.dispatch(UiEvent::Alt(false));
            }
        }
        let key = KeyEvent {
            code,
            vk,
            ctrl,
            shift,
            alt,
            repeat,
        };
        // A focused text editor with an active engine decides first; its
        // answer arrives on the UI thread through the queue, and a key it
        // does not consume is dispatched locally then (same order).
        let route = !ctrl
            && !alt
            && !event.state.contains(KeyButMask::MOD4)
            && self.ime_routes()
            && self.ibus_pending.len() < 64;
        if route {
            self.consumed_keys.insert(event.detail);
            let sent = self.ibus.send(IbusCommand::ProcessKey {
                keyval: keysym,
                keycode: event.detail as u32,
                state: ibus::modifier_state(event.state.bits()),
            });
            if sent {
                self.ibus_pending.push_back(PendingKey {
                    key,
                    keysym,
                    keycode: event.detail,
                });
                return;
            }
            self.consumed_keys.remove(&event.detail);
        }
        self.dispatch_key_local(key, keysym);
    }

    fn key_release(&mut self, event: x11rb::protocol::xproto::KeyReleaseEvent) {
        self.pressed.remove(&event.detail);
        if self.consumed_keys.remove(&event.detail) {
            return;
        }
        // An Alt released without a chord shows the access-key underlines
        // until the next key, pointer press or focus change.
        let level0 = self.keymap.keysym(event.detail, false, false);
        if (level0 == 0xffe9 || level0 == 0xffea) && self.alt_tap_pending {
            self.alt_tap_pending = false;
            if !self.alt_underlines {
                self.alt_underlines = true;
                self.dispatch(UiEvent::Alt(true));
            }
        }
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
        let property = if request.property == Atom::from(0u32) {
            request.target
        } else {
            request.property
        };
        let served = if request.selection == self.xdnd.selection {
            let Some(drag) = self.drag.as_ref() else {
                return;
            };
            if request.target == self.xdnd.targets {
                let types = if drag.uses_uri {
                    vec![self.xdnd.uri_list]
                } else {
                    vec![self.xdnd.utf8_plain, self.xdnd.text_plain]
                };
                self.conn
                    .change_property32(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        AtomEnum::ATOM,
                        &types,
                    )
                    .is_ok()
            } else if drag.uses_uri && request.target == self.xdnd.uri_list {
                self.conn
                    .change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        self.xdnd.uri_list,
                        drag.uri_list.as_bytes(),
                    )
                    .is_ok()
            } else if !drag.uses_uri
                && (request.target == self.xdnd.utf8_plain
                    || request.target == self.xdnd.text_plain)
            {
                self.conn
                    .change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        request.target,
                        drag.text.as_bytes(),
                    )
                    .is_ok()
            } else {
                false
            }
        } else if request.selection == self.clipboard_atom && self.selection_owned {
            let supported =
                request.target == self.utf8_atom || request.target == AtomEnum::STRING.into();
            if supported {
                let type_ = if request.target == self.utf8_atom {
                    self.utf8_atom
                } else {
                    AtomEnum::STRING.into()
                };
                self.conn
                    .change_property8(
                        PropMode::REPLACE,
                        request.requestor,
                        property,
                        type_,
                        self.clipboard.as_bytes(),
                    )
                    .is_ok()
            } else {
                false
            }
        } else {
            return;
        };
        let event = SelectionNotifyEvent {
            response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: if served { property } else { Atom::from(0u32) },
        };
        let _ = self
            .conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, event);
        let _ = self.conn.flush();
    }

    fn paste(&mut self) -> Option<String> {
        self.convert_selection(self.clipboard_atom, self.utf8_atom, 0)
    }

    /// Wait for a selection conversion and return the property bytes as text.
    /// Used by the clipboard (`CLIPBOARD`/`UTF8_STRING`) and by an XDND drop
    /// (`XdndSelection`/`text/uri-list`).
    fn convert_selection(&mut self, selection: Atom, target: Atom, time: u32) -> Option<String> {
        let _ = self.conn.convert_selection(
            self.win,
            selection,
            target,
            self.selection_property,
            time,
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
                    // A drop negotiation may still be in flight; keep the drag
                    // state authoritative and ignore the rest of the queue.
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

    /// Start a system drag carrying `data` (XDND source). The drag runs from
    /// the event loop after the current callback returns, so the application
    /// is never re-entered; `Host::drag_finished` reports the result. `false`
    /// when the payload is empty or system drags are disabled
    /// (`set_system_drag_enabled`).
    pub fn start_drag(&mut self, data: crate::drag::DragData) -> bool {
        UiHost::start_drag(self, data)
    }

    /// Enable or disable system (XDND) drags for this window. Automated runs
    /// turn them off: a synthetic pointer has no real button release to end
    /// the modal drag loop, so `Ui` keeps its in-window drag session instead.
    pub fn set_system_drag_enabled(&mut self, enabled: bool) {
        self.state.system_drag = enabled;
    }

    /// Whether system (XDND) drags are available and enabled.
    pub fn system_drag_enabled(&self) -> bool {
        self.state.system_drag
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
    // Menus (D161: self-painted X11 popups) and the Windows-only surface that
    // stays a stub so cross-platform applications compile without `cfg`.
    // -----------------------------------------------------------------------

    /// Whether a tooltip popup is currently shown (the host owns its dwell
    /// and its 5 s auto-hide).
    pub fn tooltip_visible(&self) -> bool {
        self.state.tooltip.visible
    }

    /// Whether a popup menu owns the pointer and keyboard (diagnostics).
    pub fn menu_active(&self) -> bool {
        self.state.menu_open
    }

    /// Alias for [`WindowHandle::menu_active`].
    pub fn is_menu_open(&self) -> bool {
        self.state.menu_open
    }

    /// The widget whose menu was the last one shown; `None` before the first
    /// menu (the tray menu has no widget).
    pub fn active_menu_widget(&self) -> Option<WidgetId> {
        self.state.menu_target.and_then(|(widget, _)| widget)
    }

    /// Which path produced the last menu (context, chrome or programmatic).
    pub fn active_menu_source(&self) -> Option<MenuSource> {
        self.state.menu_target.map(|(_, source)| source)
    }

    /// Open a popup menu from application code. `anchor` is the popup's
    /// top-left in client DIPs; `avoid` is a control rectangle the popup must
    /// not cover (it flips above it). Deferred like a context menu: the popup
    /// opens from the event loop, the `MenuEvent` hook sees it and the
    /// selection is replayed through [`crate::Host::menu_command`]. An empty
    /// menu requests nothing; a second request before the loop runs replaces
    /// the first.
    pub fn open_menu(
        &mut self,
        widget: WidgetId,
        menu: Menu,
        anchor: Point,
        avoid: Option<Rect>,
    ) {
        self.state.request_menu(MenuRequest {
            widget,
            menu,
            anchor,
            avoid,
            source: MenuSource::Programmatic,
        });
    }

    /// Deliver a menu selection without showing the popup: the `MenuEvent`
    /// hook sees `Selected` (and may rewrite or consume the command) and the
    /// command then takes the normal `Host::menu_command` replay path. Queued
    /// so it is safe from a `Host` callback; `true` means it was queued.
    pub fn menu_click(&mut self, widget: WidgetId, command: u32) -> bool {
        self.state.pending_menu_click = Some((widget, command));
        true
    }

    /// The model is kept for [`WindowHandle::menu_bar`]; no top-level window
    /// bar is drawn on Linux (applications use the `MenuBar` widget, whose
    /// drop-downs open through the popup menu path).
    pub fn set_menu_bar(&mut self, menu_bar: Option<MenuBarModel>) {
        self.state.menu_bar = menu_bar;
    }

    /// The menu bar model passed to [`WindowBuilder::menu_bar`] or
    /// [`WindowHandle::set_menu_bar`]; no native bar is drawn on Linux.
    pub fn menu_bar(&self) -> Option<&MenuBarModel> {
        self.state.menu_bar.as_ref()
    }

    /// Always `false` on Linux: there is no non-client menu bar.
    pub fn menu_bar_installed(&self) -> bool {
        false
    }

    /// Edit the stored model; returns whether it changed. No native redraw
    /// follows on Linux (the `MenuBar` widget owns its own model).
    pub fn edit_menu_bar(&mut self, edit: impl FnOnce(&mut MenuBarModel) -> bool) -> bool {
        let Some(model) = self.state.menu_bar.as_mut() else {
            return false;
        };
        edit(model)
    }

    /// Close the open popup (no selection). The popup loop checks the flag on
    /// its next iteration, so this is best called from a `MenuEvent` hook.
    pub fn dismiss_menu(&mut self) {
        if self.state.menu_open {
            self.state.menu_dismiss = true;
        }
    }

    /// Always `false` on Linux: the popup is modal and owns the model while it
    /// is up, so a live edit from a timer cannot reach it. Edit the model in
    /// the `MenuEvent::Opening`/`Opened` hook instead.
    pub fn edit_open_menu(&mut self, _edit: impl FnOnce(&mut Menu)) -> bool {
        false
    }

    /// Alias for [`WindowHandle::dismiss_menu`].
    pub fn dismiss_context_menu(&mut self) {
        self.dismiss_menu();
    }

    /// Open the library's own themed color window (D118). The result arrives
    /// as [`crate::dialog::DialogResult::ColorWindow`] in
    /// [`crate::Host::dialog_finished`].
    pub fn show_color_window(&mut self, initial: Rgba, allow_alpha: bool) -> DialogId {
        self.show_dialog(crate::dialog::ColorWindow::new(initial).allow_alpha(allow_alpha))
    }

    /// Show a native dialog on its own worker thread. The result arrives
    /// through [`crate::Host::dialog_finished`], correlated by the returned
    /// [`DialogId`]; a modal dialog drops this window's input until then.
    ///
    /// File and folder pickers use the XDG Desktop Portal; without a portal
    /// (or without its service) the request reports a cancellation. Messages,
    /// fonts and colors are themed windows owned by this one.
    pub fn show_dialog(&mut self, dialog: impl Into<Dialog>) -> DialogId {
        let dialog = dialog.into();
        let id = DialogId(self.state.next_dialog_id.max(1));
        self.state.next_dialog_id = self.state.next_dialog_id.wrapping_add(1).max(1);
        // A popup menu or tooltip would stay above the dialog; close it.
        if self.state.menu_open {
            self.state.menu_dismiss = true;
        }
        self.state.hide_tooltip();
        let modal = dialog.modal();
        let canceled = dialog.canceled_result();
        let theme = self.state.theme.clone();
        let dark = self.state.dark;
        let parent = self.state.win;
        if modal {
            self.state.modal_dialogs = self.state.modal_dialogs.saturating_add(1);
        }
        let Some(queue) = self.state.dialogs.worker() else {
            if modal {
                self.state.modal_dialogs = self.state.modal_dialogs.saturating_sub(1);
            }
            self.state.dialogs.post(dialog::DialogDone {
                id,
                modal,
                result: canceled,
            });
            return id;
        };
        let spawned = std::thread::Builder::new()
            .name("bamboo-ui-dialog".to_string())
            .spawn(move || {
                let result = dialog::show(
                    &dialog,
                    modal
                        .then_some(parent)
                        .map(|xid| crate::dialog::DialogParent::Raw(xid as isize)),
                    modal,
                    &theme,
                    dark,
                );
                queue.post(dialog::DialogDone { id, modal, result });
            });
        if spawned.is_err() {
            // No worker: report a dismissal so the application is not left
            // waiting for a callback that will never come.
            if modal {
                self.state.modal_dialogs = self.state.modal_dialogs.saturating_sub(1);
            }
            self.state.dialogs.post(dialog::DialogDone {
                id,
                modal,
                result: canceled,
            });
        }
        id
    }

    /// Install, update or remove the primary tray icon (id 0) as a
    /// StatusNotifierItem. The icon's `Menu` is not served through DBusMenu
    /// yet: a right click reports `TrayAction::RightClick` and the
    /// application shows its own menu.
    pub fn set_tray_icon(&mut self, tray: Option<TrayIcon>) {
        let _ = self.update_tray(0, tray);
    }

    /// Install, update or remove one tray icon by application id. `false` when
    /// the session bus or the status-notifier watcher is unavailable.
    pub fn set_tray_icon_at(&mut self, id: u32, tray: Option<TrayIcon>) -> bool {
        self.update_tray(id, tray)
    }

    /// Whether a status-notifier watcher accepted the primary tray icon.
    pub fn tray_icon_visible(&self) -> bool {
        self.state.tray.visible()
    }

    fn update_tray(&mut self, id: u32, tray: Option<TrayIcon>) -> bool {
        match tray {
            Some(tray) => {
                let app_id = self.state.app_id.clone().unwrap_or_default();
                let window = self.state.win;
                self.state.tray.set(id, &tray, window, &app_id)
            }
            None => self.state.tray.remove(id),
        }
    }

    /// Windows only: always `false` on Linux.
    pub fn register_notification_shortcut(&self, _display_name: &str) -> bool {
        false
    }

    /// Post a desktop notification (`org.freedesktop.Notifications`). The
    /// notification's AppUserModelID is used as the sender name; a `tag`/
    /// `group` pair replaces the previous notification with the same pair.
    /// `Toast` means the desktop notification service accepted it; there is
    /// no tray-balloon fallback on Linux.
    pub fn notify(&mut self, notification: &Notification) -> NotificationResult {
        let app_name = notification
            .app_id_str()
            .map(str::to_string)
            .or_else(|| self.state.app_id.clone())
            .unwrap_or_default();
        let replace = notification
            .tag_text()
            .map(|tag| format!("{}:{tag}", notification.group_text().unwrap_or("")));
        let shown = self.state.notifications.show(
            &app_name,
            None,
            notification.title_text(),
            notification.body_text(),
            Urgency::Normal,
            notification.is_silent(),
            replace.as_deref(),
        );
        if shown.is_some() {
            NotificationResult::Toast
        } else {
            NotificationResult::Failed
        }
    }

    /// Show a desktop notification (the Linux equivalent of a tray balloon on
    /// the primary icon). `false` when no session bus or notification service
    /// is available.
    pub fn show_tray_balloon(&mut self, title: &str, text: &str, icon: MessageIcon) -> bool {
        let app_name = self.state.app_id.clone().unwrap_or_default();
        self.state
            .notifications
            .show(
                &app_name,
                None,
                title,
                text,
                urgency_for(icon),
                false,
                None,
            )
            .is_some()
    }

    /// Like [`WindowHandle::show_tray_balloon`], but only id 0 exists on
    /// Linux (there is one notification service, not per-icon balloons).
    pub fn show_tray_balloon_on(
        &mut self,
        id: u32,
        title: &str,
        text: &str,
        icon: MessageIcon,
    ) -> bool {
        if id != 0 {
            return false;
        }
        self.show_tray_balloon(title, text, icon)
    }

    /// Register a system-wide hotkey with `XGrabKey`. `false` means the chord
    /// has no keycode in the current map or another client already owns it.
    /// Registering the same hotkey again is a no-op returning `true`; the key
    /// arrives as [`crate::Host::hotkey`] and registrations are released when
    /// the window is destroyed.
    pub fn register_hotkey(&mut self, hotkey: Hotkey) -> bool {
        self.state.grab_hotkey(hotkey)
    }

    /// Every global hotkey currently registered, in registration order.
    pub fn registered_hotkeys(&self) -> Vec<Hotkey> {
        self.state
            .hotkeys
            .iter()
            .map(|(hotkey, _)| *hotkey)
            .collect()
    }

    /// Application window shortcuts (`register_window_hotkey`) only; the menu
    /// bar's accelerators are derived and absent on Linux (no native bar).
    pub fn registered_window_hotkeys(&self) -> &[(Hotkey, u32)] {
        &self.state.window_hotkeys
    }

    /// Remove a registration installed with [`WindowHandle::register_hotkey`].
    /// `false` when it was not registered.
    pub fn unregister_hotkey(&mut self, hotkey: Hotkey) -> bool {
        self.state.ungrab_hotkey(hotkey)
    }

    /// Register a window shortcut: while this window receives the key,
    /// `hotkey` fires [`crate::Host::menu_bar_command`] with `command` (after
    /// the [`crate::menu::MenuEvent`] hook) and the page never sees the chord.
    /// `false` when `command` is 0, the chord has no modifier and is not a
    /// function key, or the chord is already registered here.
    pub fn register_window_hotkey(&mut self, hotkey: Hotkey, command: u32) -> bool {
        if command == 0 || !hotkey.is_global_safe() {
            return false;
        }
        if self
            .state
            .window_hotkeys
            .iter()
            .any(|(chord, _)| *chord == hotkey)
        {
            return false;
        }
        self.state.window_hotkeys.push((hotkey, command));
        true
    }

    /// Remove a window shortcut installed with
    /// [`WindowHandle::register_window_hotkey`].
    pub fn unregister_window_hotkey(&mut self, hotkey: Hotkey) -> bool {
        let before = self.state.window_hotkeys.len();
        self.state
            .window_hotkeys
            .retain(|(chord, _)| *chord != hotkey);
        self.state.window_hotkeys.len() != before
    }

    /// Remove every application window shortcut.
    pub fn clear_window_hotkeys(&mut self) {
        self.state.window_hotkeys.clear();
    }

    /// Active window shortcuts: application registrations first, then menu
    /// accelerators (empty on Linux, which has no native menu bar).
    pub fn window_hotkeys(&self) -> Vec<(Hotkey, u32)> {
        let mut all = self.state.window_hotkeys.clone();
        for entry in &self.state.menu_hotkeys {
            if !all.iter().any(|(chord, _)| *chord == entry.0) {
                all.push(*entry);
            }
        }
        all
    }

    /// Accelerators derived from an installed menu bar (always empty on Linux).
    pub fn menu_hotkeys(&self) -> Vec<(Hotkey, u32)> {
        self.state.menu_hotkeys.clone()
    }

    /// Capture the next chord for a shortcut editor. Until it finishes, key
    /// presses are consumed before the application sees them (including their
    /// translated character); modifier-only presses keep waiting. The result
    /// arrives as [`crate::Host::hotkey_captured`].
    pub fn begin_hotkey_capture(&mut self) {
        self.state.begin_hotkey_capture();
    }

    /// Abort an active capture, reporting `None`.
    pub fn cancel_hotkey_capture(&mut self) {
        self.state.cancel_hotkey_capture();
    }

    /// Whether a shortcut capture is in progress (diagnostics and tests).
    pub fn hotkey_capture_active(&self) -> bool {
        self.state.hotkey_capture
    }

    /// Always `false` on Linux: non-Windows editors are painted, not native.
    pub fn edit_active(&self) -> bool {
        false
    }

    /// No-op on Linux: there is no native editor to commit.
    pub fn end_edit(&mut self) {}

    /// Mark the AT-SPI tree stale. The event loop rebuilds it from
    /// `Host::a11y_nodes` after the current callback returns. A no-op when no
    /// accessibility bus is available.
    pub fn a11y_refresh(&mut self) {
        if self.state.a11y.active() {
            self.state.a11y_dirty = true;
        }
    }

    /// Mark the AT-SPI tree stale so the focused state is re-read; the refresh
    /// diffs it and emits the focus `StateChanged` event.
    pub fn a11y_focus(&mut self, _id: Option<WidgetId>) {
        if self.state.a11y.active() {
            self.state.a11y_dirty = true;
        }
    }

    /// Emit an AT-SPI announcement; polite keeps only the newest message.
    pub fn a11y_announce(&mut self, text: impl Into<String>) {
        self.state.a11y.announce(text.into(), false);
    }

    /// Like [`WindowHandle::a11y_announce`], with an explicit priority:
    /// `Assertive` interrupts the current utterance.
    pub fn a11y_announce_with(
        &mut self,
        text: impl Into<String>,
        priority: AnnouncementPriority,
    ) {
        let assertive = matches!(priority, AnnouncementPriority::Assertive);
        self.state.a11y.announce(text.into(), assertive);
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
    fn start_drag(&mut self, data: DragData) -> bool {
        self.state.start_drag(data)
    }

    fn set_tooltip(&mut self, target: Option<TooltipRequest<'_>>) {
        self.state.update_tooltip(target);
    }

    fn show_context_menu(&mut self, request: ContextMenuRequest<'_>) {
        self.state.request_menu(MenuRequest {
            widget: request.widget,
            menu: request.menu.clone(),
            anchor: request.anchor,
            avoid: request.avoid,
            source: request.source,
        });
    }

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

    fn set_ime_active(&mut self, active: bool) {
        self.state.set_ime_active(active);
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
    /// Mark the window modal to its owner (`_NET_WM_STATE_MODAL`). The host
    /// also drops the owner's input while a modal dialog is up, because not
    /// every window manager enforces the state.
    modal: bool,
    /// Connect the window to the IBus input method (default true). Dialog
    /// windows that carry no text entry pass `false`.
    ime: bool,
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
            modal: false,
            ime: true,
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

    /// Mark the window modal to its owner (`_NET_WM_STATE_MODAL`). Only a
    /// dialog host uses this; the state is also enforced by the owner's own
    /// input filtering.
    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// Connect the window to the IBus input method (the default). A dialog
    /// window without a text field passes `false`, so it starts no context.
    pub fn ime(mut self, ime: bool) -> Self {
        self.ime = ime;
        self
    }

    /// The Wayland xdg-foreign parent handle. The X11 host has no use for it
    /// (the dialog passes `owner` there instead); kept so shared dialog code
    /// compiles for both Linux backends.
    pub fn wayland_parent(self, _handle: impl Into<String>) -> Self {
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
        let xdnd = XdndAtoms::new(&conn)?;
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
        // Advertise XDND version 5 so file managers can drop files/folders.
        conn.change_property32(PropMode::REPLACE, win, xdnd.aware, AtomEnum::ATOM, &[5])
            .map_err(io_other)?;
        let gc = conn.generate_id().map_err(io_other)?;
        conn.create_gc(gc, win, &CreateGCAux::default())
            .map_err(io_other)?;
        let keymap = KeyMap::new(&conn)?;
        let mut painter = crate::painter::Painter::new();
        painter.set_theme(&self.theme, self.dark);
        let shm = ShmBuffer::new(&conn, width, height);
        let (wake_read, wake_write) = UnixStream::pair().map_err(io_other)?;
        let _ = wake_read.set_nonblocking(true);
        let _ = wake_write.set_nonblocking(true);
        // Dialog results and IBus signals share the tray's wake pipe; their
        // producers get a duplicate of its write end.
        let dialog_wake = wake_write.try_clone().map_err(io_other)?;
        let ibus = if self.ime {
            Ibus::start(wake_write.try_clone().map_err(io_other)?)
        } else {
            Ibus::inactive()
        };
        let (a11y_wake_read, a11y_wake_write) = UnixStream::pair().map_err(io_other)?;
        let _ = a11y_wake_read.set_nonblocking(true);
        let _ = a11y_wake_write.set_nonblocking(true);
        let a11y = A11yBus::start(
            a11y_wake_write,
            self.app_id.clone().unwrap_or_default(),
            self.title.clone(),
        );
        let state = WindowState {
            conn,
            win,
            root: screen.root,
            gc,
            depth: screen.root_depth,
            root_visual: screen.root_visual,
            wm_delete,
            shm,
            software: SoftwareResources::new(),
            upload: Vec::new(),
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
            window_hotkeys: self.window_hotkeys,
            menu_hotkeys: Vec::new(),
            hotkeys: Vec::new(),
            hotkey_capture: false,
            consumed_keys: HashSet::new(),
            xdnd,
            xdnd_source: None,
            xdnd_accepted: false,
            xdnd_uri: false,
            xdnd_over: false,
            xdnd_pos: Point::default(),
            system_drag: true,
            pending_drag: None,
            drag: None,
            notifications: Notifications::default(),
            tray: StatusNotifier::new(wake_write),
            wake_read,
            a11y,
            a11y_dirty: false,
            a11y_wake_read,
            app_id: self.app_id,
            title: self.title,
            theme: self.theme,
            dark: self.dark,
            pending_menu: None,
            pending_menu_click: None,
            menu_open: false,
            menu_dismiss: false,
            menu_target: None,
            dialogs: DialogQueue::new(dialog_wake),
            modal_dialogs: 0,
            next_dialog_id: 1,
            ibus,
            ime_active: false,
            ibus_pending: VecDeque::new(),
            tooltip: TooltipState::default(),
            alt_tap_pending: false,
            alt_underlines: false,
        };
        let mut state = state;
        // An owned window (a dialog) stays above its owner; a modal one also
        // asks the WM to treat the owner as blocked. The host's own input
        // filtering is the enforcement that does not depend on the WM.
        if let Some(owner) = self.owner {
            if owner > 0 {
                let owner = owner as Window;
                let _ = state.conn.change_property32(
                    PropMode::REPLACE,
                    state.win,
                    AtomEnum::WM_TRANSIENT_FOR,
                    AtomEnum::WINDOW,
                    &[owner],
                );
                if self.modal {
                    if let Ok(net_state) = intern(&state.conn, b"_NET_WM_STATE") {
                        if let Ok(modal) = intern(&state.conn, b"_NET_WM_STATE_MODAL") {
                            let _ = state.conn.change_property32(
                                PropMode::REPLACE,
                                state.win,
                                net_state,
                                AtomEnum::ATOM,
                                &[modal],
                            );
                        }
                    }
                }
            }
        }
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
            state.run_pending_drag();
            state.run_pending_menu_click();
            state.run_pending_menu();
            state.dispatch_tray_events();
            state.dispatch_dialog_results();
            state.dispatch_ibus();
            state.refresh_a11y();
            state.dispatch_a11y_actions();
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
                .map(crate::platform::linux_common::poll_timeout)
                .unwrap_or(-1);
            let x11 = state.conn.stream().as_raw_fd();
            let wake = state.wake_read.as_raw_fd();
            let a11y = state.a11y_wake_read.as_raw_fd();
            let mut fds = [
                libc::pollfd {
                    fd: x11,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: wake,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: a11y,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            unsafe {
                libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an unobscured 24-bit Xvfb window (scripts/linux-smoke.sh)"]
    fn x11_presents_full_and_partial_frames() {
        const PATCH: Rect = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
        struct Probe {
            painted: bool,
            partial: bool,
        }
        impl Host for Probe {
            fn started(&mut self, window: &mut WindowHandle<'_>) {
                window.set_animation_timer(Some(Duration::from_millis(20)));
            }

            fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
                for rect in ctx.dirty {
                    ctx.canvas.fill_rect(*rect, crate::color::Color::rgb([255; 3]));
                }
                if self.partial {
                    ctx.canvas.fill_rect(PATCH, crate::color::Color::rgb([0; 3]));
                }
                self.painted = true;
            }

            fn timer(&mut self, window: &mut WindowHandle<'_>) {
                if !std::mem::take(&mut self.painted) {
                    return;
                }
                // On this connection GetImage runs after the queued uploads.
                // Checking the CPU buffer alone would miss a rejected SHM attach.
                let state = &window.state;
                let image = state
                    .conn
                    .get_image(ImageFormat::Z_PIXMAP, state.win, 2, 2, 32, 1, u32::MAX)
                    .unwrap()
                    .reply()
                    .unwrap();
                let inside = if self.partial { 0 } else { 255 };
                assert_eq!(image.data[..3], [inside; 3]);
                assert_eq!(image.data[31 * 4..31 * 4 + 3], [255; 3]);
                if self.partial {
                    window.request_close();
                } else {
                    self.partial = true;
                    window.invalidate(PATCH);
                }
            }
        }

        WindowBuilder::new(Probe {
            painted: false,
            partial: false,
        })
        .size(160.0, 100.0)
        .ime(false)
        .run()
        .unwrap();
    }

    fn chord(spec: &str) -> Hotkey {
        Hotkey::parse(spec).expect("valid chord")
    }

    #[test]
    fn window_shortcuts_match_the_exact_modifier_state() {
        let table = [(chord("Ctrl+Alt+M"), 40u32)];
        let ctrl_alt = hotkey_modifiers(KeyButMask::CONTROL | KeyButMask::MOD1);
        assert_eq!(
            hotkey_command(&table, 0x4D, ctrl_alt),
            Some(40),
            "the registered chord fires"
        );
        let ctrl = hotkey_modifiers(KeyButMask::CONTROL);
        assert_eq!(
            hotkey_command(&table, 0x4D, ctrl),
            None,
            "Ctrl+M is not Ctrl+Alt+M"
        );
        let ctrl_alt_shift =
            hotkey_modifiers(KeyButMask::CONTROL | KeyButMask::MOD1 | KeyButMask::SHIFT);
        assert_eq!(
            hotkey_command(&table, 0x4D, ctrl_alt_shift),
            None,
            "an extra modifier does not match"
        );
    }

    #[test]
    fn grab_mask_maps_the_shared_modifiers() {
        assert_eq!(hotkey_grab_mask(HotkeyModifiers::NONE), 0);
        assert_eq!(
            hotkey_grab_mask(hotkey_modifiers(KeyButMask::CONTROL | KeyButMask::MOD1)),
            u16::from(ModMask::CONTROL) | u16::from(ModMask::M1)
        );
        assert_eq!(
            hotkey_grab_mask(
                chord("Super+F5").modifiers
            ),
            u16::from(ModMask::M4)
        );
    }

    #[test]
    fn the_menu_key_reaches_the_context_menu_shortcut() {
        assert_eq!(keysym_key(0xff67), Some(KeyCode::Other(0x5d)));
        assert_eq!(keysym_key(0xffc7), Some(KeyCode::Function(10)));
    }

    #[test]
    fn modifier_keysyms_keep_shortcut_capture_waiting() {
        for keysym in [0xffe1, 0xffe3, 0xffe9, 0xffeb, 0xfe03] {
            assert!(is_modifier_keysym(keysym), "{keysym:#x} is a modifier");
        }
        for keysym in [0x0061, 0xffbe, 0xff1b] {
            assert!(!is_modifier_keysym(keysym), "{keysym:#x} is a key");
        }
    }

    #[test]
    fn uri_lists_become_file_paths() {
        let text = "# a comment\r\nfile:///home/me/a.mp3\r\nfile:///home/me/b%20c.flac\r\n";
        let DragData::Files(paths) = parse_drop_text(text, true) else {
            panic!("expected files");
        };
        assert_eq!(paths[0], PathBuf::from("/home/me/a.mp3"));
        assert_eq!(paths[1], PathBuf::from("/home/me/b c.flac"));
    }

    #[test]
    fn a_non_file_uri_stays_text() {
        let data = parse_drop_text("https://example.com/a.mp3\r\n", true);
        assert_eq!(data.as_text(), Some("https://example.com/a.mp3"));
        let plain = parse_drop_text("just words", false);
        assert_eq!(plain.as_text(), Some("just words"));
    }

    #[test]
    fn xdnd_points_round_trip() {
        for (x, y) in [(10i16, 20i16), (-5, 4000), (0, 0), (i16::MAX, i16::MIN)] {
            assert_eq!(unpack_coords(pack_coords(x, y)), (x, y));
        }
    }

    #[test]
    fn drag_uri_lists_percent_encode_paths() {
        let data = DragData::files(["/home/me/a b.mp3", "/home/me/曲.flac"]);
        assert_eq!(
            build_uri_list(&data),
            "file:///home/me/a%20b.mp3\r\nfile:///home/me/%E6%9B%B2.flac\r\n"
        );
    }

    #[test]
    fn text_drags_use_the_text_payload() {
        assert_eq!(build_uri_list(&DragData::text("hello")), "hello");
        assert_eq!(percent_encode("a-b_c.d~e/f"), "a-b_c.d~e/f");
    }
}

