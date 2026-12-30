// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Linux Wayland host.
//!
//! Enabled with `--features wayland` on Linux. It opens an `xdg_toplevel`
//! through `wl_shm`, paints with the portable [`SoftwareCanvas`] the X11 host
//! also uses, and maps `wl_seat` pointer/keyboard input to the neutral
//! [`UiEvent`](crate::event::Event). Self-painted `xdg_popup` menus and
//! tooltips reuse `platform::menu_view`; D-Bus surfaces (notifications, tray,
//! AT-SPI, dialogs) come from `platform::linux_common`; text input uses
//! `zwp_text_input_v3` (v1 fallback) and fractional scaling uses
//! `wp_fractional_scale_v1` + `wp_viewporter`.
//!
//! WSLg advertises `xdg_wm_base`, `wl_shm`, `wl_seat`, `wl_data_device_manager`,
//! `wp_viewporter` and only `zwp_text_input_manager_v1`; the host draws no
//! server title bar there (no `xdg-decoration`) and uses the v1 adapter.

mod keyboard;
mod pointer;
mod presentation;
mod text_input;

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
    wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat,
    wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_v1,
};
use wayland_protocols::wp::text_input::zv1::client::{
    zwp_text_input_manager_v1, zwp_text_input_v1,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
};
use wayland_protocols::xdg::foreign::zv2::client::{
    zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2,
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};

use self::text_input::{TextInputRequest, TextInputState};

use crate::a11y::AnnouncementPriority;
use crate::backend::{Canvas, Renderer, TextAlign};
use crate::backend::linux::software::{SoftwareCanvas, SoftwareResources};
use crate::color::Rgba;
use crate::dialog::{Dialog, DialogId, MessageIcon};
use crate::drag::{DragData, DropEffect};
use crate::event::{
    Cursor, Event as UiEvent, KeyCode, KeyEvent, MouseButton, PointerModifiers,
};
use crate::geometry::{Point, Rect, Size};
use crate::host::{CloseReason, Host, PaintCtx, WindowVisualState};
use crate::hotkey::{Hotkey, HotkeyModifiers};
use crate::menu::{Menu, MenuBarModel, MenuDecision, MenuEntry, MenuEvent, MenuSource};
use crate::notification::{Notification, NotificationResult};
use crate::platform::linux_common::a11y_bus::A11yBus;
use crate::platform::linux_common::dialog::{self, DialogQueue};
use crate::platform::linux_common::notifications::{Notifications, Urgency};
use crate::platform::linux_common::status_notifier::StatusNotifier;
use crate::platform::menu_view::{self, PanelLayout, TypeAhead};
use crate::theme::{Palette, ThemeSettings};
use crate::tray::TrayIcon;
use crate::ui::{ContextMenuRequest, TooltipAnchor, TooltipRequest, UiHost};
use crate::WidgetId;

use super::RunResult;

/// Marker for "a notch scrolls a page" in [`wheel_lines`].
pub const WHEEL_PAGE_LINES: f32 = 100.0;

/// Lines one wheel notch scrolls on Wayland (no portable system setting).
pub const fn wheel_lines() -> f32 {
    3.0
}

/// Height of the client-side title bar (DIPs). WSLg advertises no
/// `xdg-decoration`, so the host draws its own frame.
const TITLE_H: f32 = 30.0;
/// Width of the client-side border (DIPs).
const BORDER: f32 = 1.0;

fn put_px(buffer: &mut [u8], stride: usize, width: usize, height: usize, x: usize, y: usize, bgra: [u8; 4]) {
    if x >= width || y >= height {
        return;
    }
    let index = y * stride + x * 4;
    if index + 4 <= buffer.len() {
        buffer[index..index + 4].copy_from_slice(&bgra);
    }
}

fn fill_rect(
    buffer: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    bgra: [u8; 4],
) {
    for y in y0..y1.min(height) {
        for x in x0..x1.min(width) {
            put_px(buffer, stride, width, height, x, y, bgra);
        }
    }
}

/// Paint the title bar (rows `0..title_px`) into the top strip of the buffer.
fn draw_chrome(
    buffer: &mut [u8],
    width: usize,
    title_px: usize,
    stride: usize,
    scale: f32,
    close_hover: bool,
) {
    let background = [48, 45, 44, 255];
    fill_rect(buffer, stride, width, title_px, 0, 0, width, title_px, background);

    // A close button at the right of the title bar.
    let box_size = (((TITLE_H - 12.0) * scale).round() as usize).clamp(12, title_px.max(12));
    let margin = (8.0 * scale).round() as usize;
    let x0 = width.saturating_sub(box_size + margin);
    let y0 = title_px.saturating_sub(box_size) / 2;
    let fill = if close_hover {
        [74, 74, 214, 255]
    } else {
        [58, 58, 58, 255]
    };
    fill_rect(
        buffer,
        stride,
        width,
        title_px,
        x0,
        y0,
        x0 + box_size,
        y0 + box_size,
        fill,
    );

    // A small "x" inside the close button.
    let inset = (box_size / 4).max(2);
    let ink = [220, 220, 220, 255];
    let span = box_size.saturating_sub(inset * 2);
    for step in 0..span {
        put_px(buffer, stride, width, title_px, x0 + inset + step, y0 + inset + step, ink);
        put_px(
            buffer,
            stride,
            width,
            title_px,
            x0 + box_size - inset - 1 - step,
            y0 + inset + step,
            ink,
        );
    }
}

/// Paint a 1-DIP border around the content region (under the title bar).
fn draw_border(buffer: &mut [u8], width: usize, height: usize, stride: usize, scale: f32) {
    let border = ((BORDER * scale).round() as usize).max(1);
    let color = [78, 76, 74, 255];
    fill_rect(buffer, stride, width, height, 0, 0, border, height, color);
    fill_rect(
        buffer,
        stride,
        width,
        height,
        width.saturating_sub(border),
        0,
        width,
        height,
        color,
    );
    fill_rect(
        buffer,
        stride,
        width,
        height,
        0,
        height.saturating_sub(border),
        width,
        height,
        color,
    );
}

// ---------------------------------------------------------------------------
// Shared memory
// ---------------------------------------------------------------------------

struct Mapped {
    ptr: *mut u8,
    len: usize,
    file: std::fs::File,
}

/// Dispatch data that marks a popup `xdg_surface` (the toplevel uses `()`).
struct PopupTag;

/// Tag for the input-transparent tooltip popup.
struct TooltipTag;

struct MenuRequest {
    widget: Option<WidgetId>,
    menu: Menu,
    anchor: Point,
    source: MenuSource,
}

struct MenuPopup {
    surface: wl_surface::WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    popup: xdg_popup::XdgPopup,
    /// Maps the scaled buffer onto the panel's logical size (stage 5).
    surface_viewport: Option<wp_viewport::WpViewport>,
    frames: [Option<Frame>; 2],
    repaint: bool,
    px_w: u16,
    px_h: u16,
    layout: PanelLayout,
    menu: Menu,
    highlighted: Option<usize>,
    configured: bool,
    opened: bool,
    scroll: f32,
    viewport: f32,
    parent_row: Option<usize>,
}

impl Drop for Mapped {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr.cast(), self.len);
        }
    }
}

/// One shm back buffer of the toplevel. Two are kept so the compositor can
/// still read one while the next frame is painted into the other; `busy`
/// clears when the compositor sends `wl_buffer.release`.
struct Frame {
    buffer: wl_buffer::WlBuffer,
    mapped: Mapped,
    busy: bool,
    stale: Option<crate::geometry::PxRect>,
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

/// A mapped tooltip popup: no input region, no grab, destroyed on hide.
struct TooltipPopup {
    surface: wl_surface::WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    popup: xdg_popup::XdgPopup,
    surface_viewport: Option<wp_viewport::WpViewport>,
    buffer: wl_buffer::WlBuffer,
    mapped: Mapped,
    width_px: u16,
    height_px: u16,
    size: Size,
    lines: Vec<String>,
    configured: bool,
}

const TOOLTIP_DWELL_MS: u64 = 450;
const TOOLTIP_HIDE_MS: u64 = 5_000;
const TOOLTIP_PAD_X: f32 = 8.0;
const TOOLTIP_PAD_Y: f32 = 5.0;
const TOOLTIP_MAX_WIDTH: f32 = 360.0;

fn create_shm_file(size: usize) -> io::Result<std::fs::File> {
    let name = std::ffi::CString::new("bamboo-wayland").expect("no nul");
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.set_len(size as u64)?;
    Ok(file)
}

fn make_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        unsafe { OwnedFd::from_raw_fd(fds[0]) },
        unsafe { OwnedFd::from_raw_fd(fds[1]) },
    ))
}

fn read_pipe(fd: OwnedFd, timeout_ms: i32) -> Vec<u8> {
    let raw = fd.as_raw_fd();
    let mut out = Vec::new();
    loop {
        let mut pollfd = libc::pollfd {
            fd: raw,
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut pollfd, 1, timeout_ms) } <= 0 {
            break;
        }
        let mut buf = [0u8; 8192];
        let read = unsafe { libc::read(raw, buf.as_mut_ptr().cast(), buf.len()) };
        if read <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..read as usize]);
    }
    out
}

/// Split a tooltip into lines and ellipsize each to `max_width` DIPs.
fn tooltip_layout(
    text: &str,
    max_width: f32,
    canvas: &mut SoftwareCanvas<'_>,
    painter: &crate::painter::Painter,
) -> (Size, Vec<String>) {
    let style = painter.small();
    let line_height = canvas.measure_text("Ag", style).height;
    let mut lines = Vec::new();
    let mut width = 0.0f32;
    for raw in text.split('\n') {
        let raw = raw.trim_end_matches('\r');
        let measured = canvas.measure_text(raw, style).width;
        if measured <= max_width {
            width = width.max(measured);
            lines.push(raw.to_string());
            continue;
        }
        let mut fitted = raw.to_string();
        while !fitted.is_empty() {
            let candidate = format!("{fitted}…");
            if canvas.measure_text(&candidate, style).width <= max_width {
                width = width.max(canvas.measure_text(&candidate, style).width);
                lines.push(candidate);
                break;
            }
            fitted.pop();
        }
        if fitted.is_empty() {
            lines.push('…'.to_string());
        }
    }
    let height = lines.len().max(1) as f32 * line_height;
    (Size::new(width, height), lines)
}

/// Allocate one shm buffer of `width` x `height` pixels and its mapping.
fn create_frame(
    shm: &wl_shm::WlShm,
    width: u16,
    height: u16,
    qh: &QueueHandle<WindowState>,
) -> io::Result<(wl_buffer::WlBuffer, Mapped)> {
    let len = (width as usize * height as usize)
        .checked_mul(4)
        .filter(|&bytes| bytes > 0 && bytes <= i32::MAX as usize)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid Wayland SHM size"))?;
    let file = create_shm_file(len)?;
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    let mapped = Mapped {
        ptr: ptr.cast(),
        len,
        file,
    };
    let pool = shm.create_pool(mapped.file.as_fd(), len as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        width as i32 * 4,
        wl_shm::Format::Argb8888,
        qh,
        (),
    );
    pool.destroy();
    Ok((buffer, mapped))
}

fn is_text_mime(mime: &str) -> bool {
    mime == "text/plain;charset=utf-8" || mime == "text/plain" || mime == "UTF8_STRING"
}

/// Choose the payload kind and MIME for an incoming drag: a file list wins
/// over text, then the first text MIME the source offered.
fn drag_mime_for(mimes: &[String]) -> Option<(bool, &str)> {
    if mimes.iter().any(|mime| mime == "text/uri-list") {
        return Some((true, "text/uri-list"));
    }
    for mime in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
        if mimes.iter().any(|offered| offered == mime) {
            return Some((false, mime));
        }
    }
    None
}

/// Percent-encode a URI path (RFC 3986 unreserved characters and `/` stay).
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

/// Decode `%XX` escapes in a URI path (UTF-8); invalid escapes stay literal.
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

/// The local path of a `file:` URI, or `None` for another scheme.
fn file_uri_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file:")?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let path = if rest.starts_with('/') {
        rest
    } else {
        &rest[rest.find('/')?..]
    };
    Some(std::path::PathBuf::from(percent_decode(path)))
}

/// Turn a `text/uri-list` payload into file paths, or a `text/plain` payload
/// into text. `#` lines are comments; non-`file:` URIs stay text.
fn parse_drop_text(text: &str, prefer_files: bool) -> DragData {
    if !prefer_files {
        // Plain text can contain comment markers, empty lines and literal
        // file: URLs. Only a URI list assigns special meaning to those.
        return DragData::text(text.strip_suffix("\r\n").unwrap_or(text));
    }
    let mut files = Vec::new();
    let mut other = String::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r').trim();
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
    if !files.is_empty() {
        DragData::Files(files)
    } else if !other.is_empty() {
        DragData::Text(other)
    } else {
        DragData::Files(files)
    }
}

/// `wp_fractional_scale_v1` reports the preferred scale in 120ths (120 = 1.0,
/// 180 = 1.5).
fn fractional_scale(value: u32) -> f32 {
    value as f32 / 120.0
}

/// Map a `wl_data_source.action` value to the host's drop effect.
fn dnd_effect(action: WEnum<wl_data_device_manager::DndAction>) -> DropEffect {
    let WEnum::Value(action) = action else {
        return DropEffect::None;
    };
    if action.contains(wl_data_device_manager::DndAction::Copy) {
        DropEffect::Copy
    } else if action.contains(wl_data_device_manager::DndAction::Move) {
        DropEffect::Move
    } else {
        DropEffect::None
    }
}

/// Keep dispatching Wayland events while the source writes the drop. For a
/// drag within this window, the same event loop must handle data_source.send.
struct PendingDrop {
    offer: wl_data_offer::WlDataOffer,
    reader: DropReader,
    pos: Point,
    uri: bool,
}

struct DropReader {
    pipe: std::fs::File,
    bytes: Vec<u8>,
    deadline: Instant,
}

impl DropReader {
    const IDLE_TIMEOUT: Duration = Duration::from_millis(300);

    fn new() -> io::Result<(Self, OwnedFd)> {
        let (read, write) = make_pipe()?;
        // Only our end is nonblocking. Other clients may expect a blocking writer.
        if unsafe { libc::fcntl(read.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let reader = Self {
            pipe: read.into(),
            bytes: Vec::new(),
            deadline: Instant::now() + Self::IDLE_TIMEOUT,
        };
        Ok((reader, write))
    }

    /// Read at most one chunk per event-loop turn. Only EOF completes a
    /// transfer; an idle timeout must never turn a prefix into a valid drop.
    fn poll(&mut self, now: Instant) -> io::Result<bool> {
        let mut buf = [0; 16384];
        match self.pipe.read(&mut buf) {
            Ok(0) if self.bytes.is_empty() => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(0) => Ok(true),
            Ok(n) => {
                self.bytes.extend_from_slice(&buf[..n]);
                self.deadline = now + Self::IDLE_TIMEOUT;
                Ok(false)
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(false),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && now < self.deadline => Ok(false),
            Err(e) => Err(e),
        }
    }
}

// ---------------------------------------------------------------------------
// Host state
// ---------------------------------------------------------------------------

struct WindowState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    seat: Option<wl_seat::WlSeat>,
    outputs: Vec<presentation::Output>,
    /// Stage 5: fractional scaling and the viewport that maps scaled buffers
    /// onto logical surface sizes.
    fractional_manager: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    preferred_scale: Option<f32>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    viewport: Option<wp_viewport::WpViewport>,
    /// Stage 6 (xdg-foreign): the owner exports its toplevel so a dialog on
    /// another connection can import it; a dialog window imports the handle
    /// its builder was given.
    exporter: Option<zxdg_exporter_v2::ZxdgExporterV2>,
    exported: Option<zxdg_exported_v2::ZxdgExportedV2>,
    export_handle: Option<String>,
    importer: Option<zxdg_importer_v2::ZxdgImporterV2>,
    imported: Option<zxdg_imported_v2::ZxdgImportedV2>,
    wayland_parent: Option<String>,
    /// Stage 4: text input (v3 preferred, v1 the WSLg fallback).
    text_input_manager_v3: Option<zwp_text_input_manager_v3::ZwpTextInputManagerV3>,
    text_input_manager_v1: Option<zwp_text_input_manager_v1::ZwpTextInputManagerV1>,
    text_input_v3: Option<zwp_text_input_v3::ZwpTextInputV3>,
    text_input_v1: Option<zwp_text_input_v1::ZwpTextInputV1>,
    text_input: TextInputState,
    /// `enable`/`activate` was committed; the opposite request follows the
    /// next focus change.
    text_enabled: bool,
    /// Commits issued on the v3 object (the `done` serial counts them).
    text_commits: u32,
    /// A focus/caret change needs a state flush outside the event callback.
    text_state_dirty: bool,
    /// The builder opted into an input method (`WindowBuilder::ime`).
    ime_enabled: bool,
    /// The Ui reports a focused painted editor that accepts IME text.
    ime_active: bool,
    /// Content-space caret rectangle (DIP) of the focused editor.
    caret: Option<Rect>,
    caret_on: bool,
    caret_next: Option<Instant>,
    /// Clear the Ui composition once it leaves a text session.
    clear_composition: bool,
    decoration_manager: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1>,
    decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
    server_decorated: bool,
    surface: Option<wl_surface::WlSurface>,
    xdg_surface: Option<xdg_surface::XdgSurface>,
    toplevel: Option<xdg_toplevel::XdgToplevel>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    layout: Option<keyboard::Layout>,
    repeat: keyboard::Repeat,
    input: pointer::Pointer,
    pointer: Option<wl_pointer::WlPointer>,
    pointer_surface: Option<wl_surface::WlSurface>,
    data_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    data_device: Option<wl_data_device::WlDataDevice>,
    data_source: Option<wl_data_source::WlDataSource>,
    clipboard: String,
    clipboard_offer: Option<wl_data_offer::WlDataOffer>,
    clipboard_mimes: Vec<String>,
    pending_mimes: Vec<String>,
    /// The offer the pointer is dragging over the window (target half).
    drag_offer: Option<wl_data_offer::WlDataOffer>,
    drag_mimes: Vec<String>,
    drag_mime: Option<String>,
    drag_uri: bool,
    drag_pos: Point,
    drag_entered: bool,
    pending_drop: Option<PendingDrop>,
    /// The drag this window started (source half).
    drag_source: Option<wl_data_source::WlDataSource>,
    drag_payload: Option<DragData>,
    drag_action: DropEffect,
    /// The last pointer-button press serial, required by `start_drag`.
    pointer_press_serial: Option<u32>,
    system_drag: bool,
    queue_handle: Option<QueueHandle<WindowState>>,
    connection: Option<Connection>,
    last_serial: u32,
    menu: Vec<MenuPopup>,
    pending_menu: Option<MenuRequest>,
    pending_click: Option<(WidgetId, u32)>,
    menu_widget: Option<WidgetId>,
    menu_source: MenuSource,
    menu_deadline: Option<Instant>,
    deferred_close: Option<(Option<WidgetId>, MenuSource)>,
    type_ahead: TypeAhead,
    output_size: Size,
    buffers: [Option<Frame>; 2],
    last_frame: Option<usize>,
    frame_callback: Option<wl_callback::WlCallback>,
    chrome_dirty: bool,

    scale: f32,
    dpi: f32,
    size: Size,
    total: Size,
    initial: Size,
    min_size: Size,
    pixels_w: u16,
    pixels_h: u16,
    title_px: u16,
    dirty: Vec<Rect>,
    configured: bool,
    pending: Option<(u16, u16)>,
    running: bool,
    exit_code: i32,
    started: bool,
    loaded: bool,
    active: bool,
    visible: bool,
    visual: WindowVisualState,
    title: String,
    app_id: Option<String>,
    theme: ThemeSettings,
    dark: bool,
    notifications: Notifications,
    tray: StatusNotifier,
    /// Read end of the self-pipe the D-Bus threads write when they queue a
    /// tray/dialog event for the UI thread.
    wake_read: UnixStream,
    dialogs: DialogQueue,
    next_dialog_id: u32,
    modal_dialogs: u32,
    a11y: A11yBus,
    a11y_dirty: bool,
    a11y_wake_read: UnixStream,
    hotkey_capture: bool,
    alt_tap_pending: bool,
    alt_underlines: bool,
    tooltip_text: Option<String>,
    tooltip_target: Rect,
    tooltip_anchor: TooltipAnchor,
    tooltip_due: Option<Instant>,
    tooltip_hide_at: Option<Instant>,
    tooltip_popup: Option<TooltipPopup>,
    painter: crate::painter::Painter,
    software: SoftwareResources,
    host: Option<Box<dyn Host>>,
    menu_bar: Option<MenuBarModel>,
    window_hotkeys: Vec<(Hotkey, u32)>,
    cursor: Cursor,
    pointer_pos: Point,
    close_hover: bool,
    in_content: bool,
    buttons: u32,
    modifiers: u32,
    invalidations: u64,
    animation: Option<Duration>,
    next_timer: Option<Instant>,
}

impl WindowState {
    fn full_rect(&self) -> Rect {
        Rect::from_xywh(0.0, 0.0, self.size.width.max(1.0), self.size.height.max(1.0))
    }

    fn with_host<R>(&mut self, f: impl FnOnce(&mut dyn Host, &mut WindowHandle<'_>) -> R) -> Option<R> {
        let mut host = self.host.take()?;
        let result = {
            let mut window = WindowHandle { state: self };
            f(host.as_mut(), &mut window)
        };
        self.host = Some(host);
        // A dialog can dismiss a menu from inside a host callback. Deliver
        // Closed only after the host is back, without re-entering the callback.
        if let Some((widget, source)) = self.deferred_close.take() {
            self.notify_menu_closed(widget, source);
        }
        Some(result)
    }

    fn dispatch(&mut self, event: UiEvent) {
        let _ = self.with_host(|host, window| host.event(&event, window));
    }

    fn logical_total(&self) -> (u16, u16) {
        self.pending.unwrap_or((
            self.initial.width.round().max(1.0) as u16,
            (self.initial.height + TITLE_H).round().max(1.0) as u16,
        ))
    }

    /// The client-drawn title bar height (0 when the compositor decorates).
    fn chrome_dip(&self) -> f32 {
        if self.server_decorated {
            0.0
        } else {
            TITLE_H
        }
    }

    /// Whether a logical surface position falls on the title bar's close button.
    fn close_hit(&self, x: f32, y: f32) -> bool {
        let chrome = self.chrome_dip();
        if chrome <= 0.0 || y < 0.0 || y >= chrome {
            return false;
        }
        let box_size = (chrome - 12.0).max(8.0);
        let x0 = self.total.width - box_size - 8.0;
        let y0 = (chrome - box_size) / 2.0;
        x >= x0 && x <= x0 + box_size && y >= y0 && y <= y0 + box_size
    }

    fn ensure_buffer(
        &mut self,
        total: (u16, u16),
        qh: &QueueHandle<Self>,
    ) -> io::Result<()> {
        let (lw, lh) = total;
        // Stage 5: the buffer is the logical size times the (possibly
        // fractional) scale, rounded up; a `wp_viewport` destination maps it
        // back onto the logical surface size.
        let width = ((lw as f32) * self.scale).ceil().max(1.0) as u16;
        let height = ((lh as f32) * self.scale).ceil().max(1.0) as u16;
        let title_px = if self.server_decorated {
            0
        } else {
            (TITLE_H * self.scale).round().max(0.0) as u16
        };
        if self.pixels_w == width
            && self.pixels_h == height
            && self.title_px == title_px
            && self.buffers.iter().all(Option::is_some)
        {
            return Ok(());
        }

        self.buffers = [None, None];
        self.last_frame = None;
        self.frame_callback = None;
        self.chrome_dirty = true;

        let shm = self
            .shm
            .clone()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "no wl_shm"))?;
        for slot in self.buffers.iter_mut() {
            let (buffer, mapped) = create_frame(&shm, width, height, qh)?;
            *slot = Some(Frame {
                buffer,
                mapped,
                busy: false,
                stale: None,
            });
        }
        self.pixels_w = width;
        self.pixels_h = height;
        self.title_px = title_px;
        self.total = Size::new(lw as f32, lh as f32);

        // The application lays out the content area below the title bar. Use
        // the logical configure size directly so a fractional scale's rounded
        // buffer does not drift the content size.
        let chrome = self.chrome_dip();
        let size = Size::new(lw as f32, (lh as f32 - chrome).max(1.0));
        // A scale-only change still requires new text/layout metrics.
        self.size = size;
        let dpi = self.dpi;
        let _ = self.with_host(|host, window| host.resize(size, dpi, window));
        self.dirty.clear();
        self.dirty.push(self.full_rect());
        Ok(())
    }

    fn paint(&mut self) -> io::Result<()> {
        if self.frame_callback.is_some() || !self.visible || (self.dirty.is_empty() && !self.chrome_dirty) {
            return Ok(());
        }
        let Some(index) = (0..self.buffers.len())
            .find(|&index| self.buffers[index].as_ref().is_some_and(|frame| !frame.busy))
        else {
            return Ok(());
        };
        let mut dirty = std::mem::take(&mut self.dirty);
        // A widget may paint its entire bounds. Repaint the whole clip if
        // there are multiple pieces so overlaps in the gap stay correct.
        if dirty.len() > 1 {
            let region = dirty.iter().copied().reduce(Rect::union).unwrap();
            dirty.clear();
            dirty.push(region);
        }
        let width = self.pixels_w as usize;
        let height = self.pixels_h as usize;
        let title_px = self.title_px as usize;
        if width == 0 || height == 0 || height <= title_px {
            return Ok(());
        }
        let Some((ptr, len, buffer)) = self.buffers[index]
            .as_ref()
            .map(|frame| (frame.mapped.ptr, frame.mapped.len, frame.buffer.clone()))
        else {
            return Ok(());
        };
        let stride = width * 4;
        let content_h = height - title_px;
        let full = presentation::bounds(width, height);
        let clip = dirty.first().copied();
        let mut damage = clip.and_then(|rect| presentation::content_damage(rect, self.scale, title_px, full))
            .unwrap_or_default();
        if self.chrome_dirty && title_px > 0 {
            damage = damage.union(presentation::bounds(width, title_px));
        }
        if damage.is_empty() {
            self.chrome_dirty = false;
            return Ok(());
        }
        {
            // SAFETY: the selected frame has been released. Each slot owns a
            // different mapping, and the source is only read while in use.
            let pixels = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
            if let Some(last) = self.last_frame.filter(|&last| last != index)
                && let Some(source) = self.buffers[last].as_ref()
                && let Some(stale) = self.buffers[index].as_ref().and_then(|f| f.stale)
            {
                let src = unsafe { std::slice::from_raw_parts(source.mapped.ptr, source.mapped.len) };
                presentation::repair(src, pixels, stride, stale);
            }
            let (chrome, content_pixels) = pixels.split_at_mut(title_px * stride);
            if let Some(clip) = clip {
                let painter = &self.painter;
                let mut canvas = SoftwareCanvas::new(
                    content_pixels,
                    width,
                    content_h,
                    self.scale,
                    self.dpi,
                    &mut self.software,
                );
                // Widgets may draw beyond their own invalidation. Limit writes
                // to the region we track for the other buffer.
                canvas.set_damage_clip(clip);
                let mut ctx = PaintCtx {
                    painter,
                    canvas: &mut canvas,
                    dirty: &dirty,
                    size: self.size,
                    dpi: self.dpi,
                    editing: None,
                    caret_on: self.active && self.caret_on,
                    overlay: false,
                    overlay_first: false,
                    caret: None,
                };
                let Some(mut host) = self.host.take() else {
                    return Ok(());
                };
                host.paint(&mut ctx);
                self.host = Some(host);
                if ctx.caret != self.caret {
                    let caret = ctx.caret;
                    self.set_caret(caret);
                }
            }
            if self.chrome_dirty && title_px > 0 {
                draw_chrome(chrome, width, title_px, stride, self.scale, self.close_hover);
            }
            if !self.server_decorated && clip.is_some() {
                draw_border(content_pixels, width, content_h, stride, self.scale);
            }
        }
        if let (Some(surface), Some(qh)) = (&self.surface, &self.queue_handle) {
            presentation::map_buffer(surface, self.viewport.as_ref(), self.total, self.scale);
            surface.attach(Some(&buffer), 0, 0);
            presentation::damage(surface, damage);
            self.frame_callback = Some(surface.frame(qh, ()));
            surface.commit();
            for (slot, frame) in self.buffers.iter_mut().enumerate() {
                if let Some(frame) = frame {
                    if slot == index {
                        frame.busy = true;
                        frame.stale = None;
                    } else {
                        frame.stale = Some(frame.stale.map_or(damage, |area| area.union(damage)));
                    }
                }
            }
            self.last_frame = Some(index);
        }
        self.chrome_dirty = false;
        dirty.clear();
        self.dirty = dirty;
        if !self.loaded {
            self.loaded = true;
            let _ = self.with_host(|host, window| host.loaded(window));
        }
        Ok(())
    }

    fn ensure_data_device(&mut self, qh: &QueueHandle<Self>) {
        if self.data_device.is_some() {
            return;
        }
        let (Some(manager), Some(seat)) = (self.data_manager.as_ref(), self.seat.as_ref()) else {
            return;
        };
        self.data_device = Some(manager.get_data_device(seat, qh, ()));
    }

    // ── text input (stage 4) ──────────────────────────────────────────────

    /// Create the text-input object once both a manager and the seat exist.
    /// `zwp_text_input_v3` wins; v1 is the WSLg fallback. Globals arrive in
    /// one registry roundtrip, so a v1 object created before the v3 manager is
    /// gracefully replaced while no text session has started.
    fn ensure_text_input(&mut self, qh: &QueueHandle<Self>) {
        let Some(seat) = self.seat.clone() else {
            return;
        };
        if let Some(manager) = self.text_input_manager_v3.as_ref() {
            if self.text_input_v3.is_none() {
                if let Some(v1) = self.text_input_v1.take() {
                    if self.text_enabled {
                        self.text_input_v1 = Some(v1);
                        return;
                    }
                    // v1 has no destructor request; dropping the handle is the
                    // documented end of its use.
                    drop(v1);
                }
                self.text_input_v3 = Some(manager.get_text_input(&seat, qh, ()));
            }
            return;
        }
        if self.text_input_v1.is_none() {
            if let Some(manager) = self.text_input_manager_v1.as_ref() {
                self.text_input_v1 = Some(manager.create_text_input(qh, ()));
            }
        }
    }

    /// The surface may own text input: the builder opted in, the Ui reports a
    /// text session and (v3) the compositor sent `enter`.
    fn text_input_should_enable(&self) -> bool {
        if !self.ime_enabled || !self.ime_active {
            return false;
        }
        if self.text_input_v3.is_some() {
            return self.text_input.focused();
        }
        self.text_input_v1.is_some()
    }

    /// Enable/disable the input method and push the current state. Runs on the
    /// event loop, never inside a host callback.
    fn sync_text_input(&mut self) {
        let enable = self.text_input_should_enable();
        if enable != self.text_enabled {
            self.text_enabled = enable;
            if let Some(ti) = self.text_input_v3.as_ref() {
                if enable {
                    // The following state commit applies `enable` too.
                    ti.enable();
                } else {
                    self.text_input.reset_pending();
                    ti.disable();
                    ti.commit();
                    self.text_commits = self.text_commits.wrapping_add(1);
                }
            } else if let Some(ti) = self.text_input_v1.as_ref() {
                if enable {
                    if let (Some(seat), Some(surface)) =
                        (self.seat.as_ref(), self.surface.as_ref())
                    {
                        ti.activate(seat, surface);
                    }
                } else if let Some(seat) = self.seat.as_ref() {
                    ti.deactivate(seat);
                }
            }
        }
        if enable {
            self.send_text_input_state();
        }
    }

    /// The caret rectangle in surface-local coordinates (the protocol's
    /// cursor rectangle is logical, not physical, pixels).
    fn text_cursor_rect(&self) -> Option<(i32, i32, i32, i32)> {
        let rect = self.caret?;
        let chrome = self.chrome_dip();
        Some((
            rect.left.round() as i32,
            (rect.top + chrome).round() as i32,
            rect.width().round().max(1.0) as i32,
            rect.height().round().max(1.0) as i32,
        ))
    }

    /// Send content type, surrounding text and the caret rectangle, followed
    /// by a commit (v3) or `commit_state` (v1). Offsets on the wire are bytes.
    fn send_text_input_state(&mut self) {
        let surrounding = self
            .with_host(|host, _| host.ime_surrounding())
            .flatten();
        let wire = surrounding.as_ref().map(|(text, cursor, anchor)| {
            self.text_input.set_surrounding(text, *cursor, *anchor);
            self.text_input.wire_surrounding()
        });
        let caret = self.text_cursor_rect();
        if let Some(ti) = self.text_input_v3.as_ref() {
            ti.set_content_type(
                zwp_text_input_v3::ContentHint::None,
                zwp_text_input_v3::ContentPurpose::Normal,
            );
            if let Some((text, cursor, anchor)) = wire {
                ti.set_surrounding_text(text, cursor, anchor);
            }
            if let Some((x, y, width, height)) = caret {
                ti.set_cursor_rectangle(x, y, width, height);
            }
            ti.commit();
            self.text_commits = self.text_commits.wrapping_add(1);
        } else if let Some(ti) = self.text_input_v1.as_ref() {
            ti.set_content_type(
                zwp_text_input_v1::ContentHint::None,
                zwp_text_input_v1::ContentPurpose::Normal,
            );
            if let Some((text, cursor, anchor)) = wire {
                ti.set_surrounding_text(text, cursor.max(0) as u32, anchor.max(0) as u32);
            }
            if let Some((x, y, width, height)) = caret {
                ti.set_cursor_rectangle(x, y, width, height);
            }
            ti.commit_state(self.text_commits);
            self.text_commits = self.text_commits.wrapping_add(1);
        }
    }

    /// Apply the editing operations an input method asked for, in order.
    fn apply_text_input(&mut self, requests: Vec<TextInputRequest>) {
        if requests.is_empty() {
            return;
        }
        if !self.ime_active {
            return;
        }
        for request in requests {
            match request {
                TextInputRequest::Preedit { text, cursor } => {
                    let _ = self
                        .with_host(|host, window| host.ime_compose(&text, cursor, window));
                }
                TextInputRequest::Commit { text } => {
                    let _ = self.with_host(|host, window| host.ime_commit(&text, window));
                }
                TextInputRequest::Delete { offset, count } => {
                    let _ = self.with_host(|host, window| {
                        host.ime_delete_surrounding(offset, count, window)
                    });
                }
            }
        }
        // The editor text changed: resend surrounding/caret on the next flush.
        self.text_state_dirty = true;
    }

    /// Focus and caret changes are reported from inside `host.event`; defer
    /// the protocol work until the event loop can call `ime_surrounding`.
    fn flush_text_input(&mut self) {
        if std::mem::take(&mut self.clear_composition) {
            let _ = self.with_host(|host, window| host.ime_compose("", 0, window));
        }
        // Keep the dirty flag until a matching done arrives. Never defer a
        // focus change: a disable must reach the compositor immediately.
        if self.text_input.defer_updates() && self.text_enabled && self.text_input_should_enable() {
            return;
        }
        if !std::mem::take(&mut self.text_state_dirty) {
            return;
        }
        self.sync_text_input();
    }

    fn set_ime_active(&mut self, active: bool) {
        if self.ime_active == active {
            return;
        }
        self.ime_active = active;
        if !active {
            self.clear_composition = true;
        }
        self.text_state_dirty = true;
    }

    fn set_caret(&mut self, rect: Option<Rect>) {
        if self.caret != rect {
            self.caret = rect;
            self.caret_on = true;
            self.caret_next = rect.filter(|_| self.active).map(|_| Instant::now() + Duration::from_millis(530));
            self.text_state_dirty = true;
        }
    }

    fn text_input_enter(&mut self) {
        self.text_input.enter();
        self.text_state_dirty = true;
    }

    fn text_input_leave(&mut self) {
        if self.text_input.leave() {
            // The input method is gone; drop any visible composition.
            let _ = self.with_host(|host, window| host.ime_compose("", 0, window));
        }
        self.text_state_dirty = true;
    }

    // ── xdg-foreign dialog parents ────────────────────────────────────────

    /// Export the owner toplevel once it has its role (first configure), so a
    /// dialog on another connection can import it. The handle event arrives
    /// asynchronously and is stored for `show_dialog`. A dialog window (which
    /// itself has a parent) does not need to export.
    fn export_toplevel(&mut self, qh: &QueueHandle<Self>) {
        if self.exported.is_some() || self.wayland_parent.is_some() {
            return;
        }
        let (Some(exporter), Some(surface)) = (self.exporter.clone(), self.surface.clone())
        else {
            return;
        };
        self.exported = Some(exporter.export_toplevel(&surface, qh, ()));
    }

    /// Import the builder's parent handle (a dialog window) and make this
    /// toplevel transient for it. `zxdg_imported_v2.set_parent_of` is called
    /// once the dialog surface has its xdg_toplevel role.
    fn import_parent(&mut self, qh: &QueueHandle<Self>) {
        if self.imported.is_some() {
            return;
        }
        let (Some(importer), Some(handle), Some(surface)) = (
            self.importer.clone(),
            self.wayland_parent.clone(),
            self.surface.clone(),
        ) else {
            return;
        };
        let imported = importer.import_toplevel(handle, qh, ());
        imported.set_parent_of(&surface);
        self.imported = Some(imported);
    }

    /// Deliver tray/dialog/AT-SPI work queued by D-Bus threads. The self-pipes
    /// were part of the poll set; draining them is non-blocking.
    fn dispatch_dbus_events(&mut self) {
        let mut buffer = [0u8; 64];
        while let Ok(read) = self.wake_read.read(&mut buffer) {
            if read == 0 {
                break;
            }
        }
        for event in self.tray.drain() {
            let _ = self.with_host(|host, window| host.tray_event(event, window));
        }
        for done in self.dialogs.drain() {
            self.finish_dialog(done);
        }
        self.dispatch_a11y_actions();
        self.refresh_a11y();
    }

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

    fn refresh_a11y(&mut self) {
        if !self.a11y_dirty || !self.a11y.active() {
            return;
        }
        self.a11y_dirty = false;
        let Some(nodes) = self.with_host(|host, _| host.a11y_nodes()) else {
            return;
        };
        let scale = self.scale as f64;
        let size = (self.size.width as f64, self.size.height as f64);
        let title = self.title.clone();
        // Wayland has no global coordinates: the tree is window-relative and
        // the documentation says so; screen-reader geometry stays approximate.
        self.a11y.refresh(nodes, scale, (0.0, 0.0), size, title);
    }

    fn finish_dialog(&mut self, done: dialog::DialogDone) {
        if done.modal {
            self.modal_dialogs = self.modal_dialogs.saturating_sub(1);
        }
        let full = self.full_rect();
        self.dirty.push(full);
        self.invalidations = self.invalidations.wrapping_add(1);
        let _ = self.with_host(|host, window| {
            host.dialog_finished(done.id, done.result, window)
        });
    }

    fn read_clipboard(&mut self) -> Option<String> {
        // Receiving our own offer synchronously would block the thread
        // that has to service wl_data_source.send.
        if self.data_source.is_some() {
            return Some(self.clipboard.clone());
        }
        let offer = self.clipboard_offer.clone()?;
        let mime = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"]
            .iter()
            .find(|mime| self.clipboard_mimes.iter().any(|known| known == *mime))?
            .to_string();
        let (read_fd, write_fd) = make_pipe().ok()?;
        offer.receive(mime, write_fd.as_fd());
        if let Some(connection) = self.connection.as_ref() {
            let _ = connection.flush();
        }
        drop(write_fd);
        let bytes = read_pipe(read_fd, 300);
        if bytes.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(&bytes).to_string())
        }
    }

    fn write_clipboard(&mut self, text: &str) -> bool {
        let (Some(qh), Some(manager), Some(device)) =
            (&self.queue_handle, &self.data_manager, &self.data_device)
        else {
            return false;
        };
        if self.last_serial == 0 {
            return false;
        }
        let source = manager.create_data_source(qh, ());
        for mime in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
            source.offer(mime.to_string());
        }
        device.set_selection(Some(&source), self.last_serial);
        if let Some(old) = self.data_source.replace(source) {
            old.destroy();
        }
        text.clone_into(&mut self.clipboard);
        true
    }

    fn start_drag(&mut self, data: DragData) -> bool {
        if !self.system_drag || data.is_empty() {
            return false;
        }
        let (Some(qh), Some(manager), Some(device), Some(surface)) = (
            self.queue_handle.clone(),
            self.data_manager.clone(),
            self.data_device.clone(),
            self.surface.clone(),
        ) else {
            return false;
        };
        // `start_drag` needs the serial of the implicit grab: the button press
        // that started the application's drag.
        let Some(serial) = self.pointer_press_serial else {
            return false;
        };
        if let Some(source) = self.drag_source.take() {
            source.destroy();
        }
        let source = manager.create_data_source(&qh, ());
        match &data {
            DragData::Text(_) => {
                for mime in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
                    source.offer(mime.to_string());
                }
            }
            DragData::Files(_) => source.offer("text/uri-list".to_string()),
        }
        if source.version() >= 3 {
            source.set_actions(wl_data_device_manager::DndAction::Copy);
        }
        device.start_drag(Some(&source), &surface, None, serial);
        // The compositor takes the grab and consumes the matching release.
        self.pointer_press_serial = None;
        self.buttons = 0;
        self.drag_action = DropEffect::None;
        self.drag_payload = Some(data);
        self.drag_source = Some(source);
        if let Some(connection) = self.connection.as_ref() {
            let _ = connection.flush();
        }
        true
    }

    fn request_close(&mut self) {
        let allowed = self
            .with_host(|host, window| host.close_requested(CloseReason::User, window))
            .unwrap_or(true);
        if allowed {
            self.running = false;
        }
    }

    // ── menus ────────────────────────────────────────────────────────────

    fn queue_menu(&mut self, request: MenuRequest) {
        self.dismiss_menu();
        self.pending_menu = Some(request);
    }

    fn dismiss_menu(&mut self) {
        self.pending_menu = None;
        self.close_menu(None);
    }

    fn menus_open(&self) -> bool {
        !self.menu.is_empty()
    }

    fn close_menu(&mut self, command: Option<u32>) {
        self.menu_deadline = None;
        self.type_ahead.reset();
        if self.menu.is_empty() {
            return;
        }
        while let Some(popup) = self.menu.pop() {
            popup.popup.destroy();
            popup.xdg_surface.destroy();
            if let Some(viewport) = popup.surface_viewport {
                viewport.destroy();
            }
            popup.surface.destroy();
        }
        self.pointer_surface = None;
        let widget = self.menu_widget.take();
        let source = self.menu_source;
        if let Some(mut chosen) = command {
            let decision = self
                .with_host(|host, window| {
                    host.menu_event(
                        &mut MenuEvent::Selected {
                            widget,
                            source,
                            command: &mut chosen,
                        },
                        window,
                    )
                })
                .unwrap_or(MenuDecision::Pass);
            let handled = matches!(decision, MenuDecision::Handled);
            let _ = self.with_host(|host, window| {
                host.menu_event(
                    &mut MenuEvent::Closed {
                        widget,
                        source,
                        command: Some(chosen),
                    },
                    window,
                )
            });
            if !handled {
                if let Some(widget) = widget {
                    let _ =
                        self.with_host(|host, window| host.menu_command(widget, chosen, window));
                }
            }
        } else if self.host.is_none() {
            self.deferred_close = Some((widget, source));
        } else {
            self.notify_menu_closed(widget, source);
        }
    }

    fn notify_menu_closed(&mut self, widget: Option<WidgetId>, source: MenuSource) {
        let _ = self.with_host(|host, window| {
            host.menu_event(&mut MenuEvent::Closed { widget, source, command: None }, window)
        });
    }

    fn close_submenus(&mut self, keep: usize) {
        while self.menu.len() > keep + 1 {
            if let Some(popup) = self.menu.pop() {
                popup.popup.destroy();
                popup.xdg_surface.destroy();
                if let Some(viewport) = popup.surface_viewport {
                    viewport.destroy();
                }
                popup.surface.destroy();
            }
        }
    }

    fn open_pending_menu(&mut self, qh: &QueueHandle<Self>) -> io::Result<()> {
        let Some(request) = self.pending_menu.take() else {
            return Ok(());
        };
        self.build_root_menu(request, qh)
    }

    fn clamp_viewport(&self, height: f32) -> f32 {
        let available = (self.output_size.height - 24.0).max(40.0);
        height.min(available).max(20.0)
    }

    fn build_root_menu(&mut self, request: MenuRequest, qh: &QueueHandle<Self>) -> io::Result<()> {
        self.hide_tooltip();
        let mut menu = request.menu;
        self.menu_source = request.source;
        self.menu_widget = request.widget;
        if let Some(decision) = self.with_host(|host, window| {
            host.menu_event(
                &mut MenuEvent::Opening {
                    widget: request.widget,
                    source: request.source,
                    anchor: request.anchor,
                    menu: &mut menu,
                },
                window,
            )
        }) {
            if matches!(decision, MenuDecision::Handled) {
                return Ok(());
            }
        }
        if menu.entries().is_empty() {
            return Ok(());
        }

        let layout = self.menu_layout(&menu);
        let viewport = self.clamp_viewport(layout.size.height);
        let width = layout.size.width.round().max(1.0) as i32;
        let height = viewport.round().max(1.0) as i32;
        let wm = self
            .wm_base
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "xdg_wm_base unavailable"))?;
        let compositor = self
            .compositor
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "compositor unavailable"))?;

        let positioner = wm.create_positioner(qh, ());
        positioner.set_size(width, height);
        let chrome = self.chrome_dip().round() as i32;
        positioner.set_anchor_rect(
            request.anchor.x.round() as i32,
            request.anchor.y.round() as i32 + chrome,
            1,
            1,
        );
        positioner.set_anchor(xdg_positioner::Anchor::BottomLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_constraint_adjustment(
            (xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::SlideY
                | xdg_positioner::ConstraintAdjustment::FlipY)
                .bits(),
        );
        let parent = self.xdg_surface.clone();
        let surface = compositor.create_surface(qh, ());
        let surface_viewport = self
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&surface, qh, ()));
        let xdg_surface = wm.get_xdg_surface(&surface, qh, PopupTag);
        let popup = xdg_surface.get_popup(parent.as_ref(), &positioner, qh, ());
        positioner.destroy();
        if self.last_serial != 0 {
            if let Some(seat) = self.seat.as_ref() {
                popup.grab(seat, self.last_serial);
            }
        }
        surface.commit();
        self.type_ahead.reset();
        self.menu.push(MenuPopup {
            surface,
            xdg_surface,
            popup,
            surface_viewport,
            frames: [None, None],
            repaint: false,
            px_w: 0,
            px_h: 0,
            layout,
            menu,
            highlighted: None,
            configured: false,
            opened: false,
            scroll: 0.0,
            viewport,
            parent_row: None,
        });
        self.menu_deadline = std::env::var("BAMBOO_UI_MENU_TIMEOUT_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        Ok(())
    }

    fn open_submenu(
        &mut self,
        parent: usize,
        row: usize,
        qh: &QueueHandle<Self>,
    ) -> io::Result<()> {
        let (menu, row_top, parent_width, parent_xdg) = {
            let Some(popup) = self.menu.get(parent) else {
                return Ok(());
            };
            let Some(row_ref) = popup.layout.rows.get(row) else {
                return Ok(());
            };
            let Some(MenuEntry::Submenu(submenu)) = popup.menu.entries().get(row_ref.entry) else {
                return Ok(());
            };
            if submenu.is_disabled() {
                return Ok(());
            }
            (
                submenu.menu.clone(),
                row_ref.rect.top,
                popup.layout.size.width,
                popup.xdg_surface.clone(),
            )
        };
        let layout = self.menu_layout(&menu);
        let viewport = self.clamp_viewport(layout.size.height);
        let wm = self
            .wm_base
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "xdg_wm_base unavailable"))?;
        let compositor = self
            .compositor
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "compositor unavailable"))?;

        let positioner = wm.create_positioner(qh, ());
        positioner.set_size(
            layout.size.width.round().max(1.0) as i32,
            viewport.round().max(1.0) as i32,
        );
        positioner.set_anchor_rect(
            (parent_width - 2.0).round() as i32,
            row_top.round() as i32,
            1,
            1,
        );
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::TopLeft);
        positioner.set_constraint_adjustment(
            (xdg_positioner::ConstraintAdjustment::FlipX
                | xdg_positioner::ConstraintAdjustment::SlideY)
                .bits(),
        );
        let surface = compositor.create_surface(qh, ());
        let surface_viewport = self
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&surface, qh, ()));
        let xdg_surface = wm.get_xdg_surface(&surface, qh, PopupTag);
        let popup = xdg_surface.get_popup(Some(&parent_xdg), &positioner, qh, ());
        positioner.destroy();
        if self.last_serial != 0 {
            if let Some(seat) = self.seat.as_ref() {
                popup.grab(seat, self.last_serial);
            }
        }
        surface.commit();
        self.type_ahead.reset();
        self.menu.push(MenuPopup {
            surface,
            xdg_surface,
            popup,
            surface_viewport,
            frames: [None, None],
            repaint: false,
            px_w: 0,
            px_h: 0,
            layout,
            menu,
            highlighted: None,
            configured: false,
            opened: false,
            scroll: 0.0,
            viewport,
            parent_row: Some(row),
        });
        Ok(())
    }

    fn menu_layout(&mut self, menu: &Menu) -> PanelLayout {
        let mut scratch = [0u8; 4];
        let mut canvas =
            SoftwareCanvas::new(&mut scratch, 1, 1, self.scale, self.dpi, &mut self.software);
        menu_view::layout_panel(menu, &mut canvas, &self.painter)
    }

    fn ensure_menu_buffer(&mut self, index: usize, qh: &QueueHandle<Self>) -> io::Result<()> {
        let Some(popup) = self.menu.get_mut(index) else { return Ok(()) };
        let width = (popup.layout.size.width.round().max(1.0) * self.scale).ceil() as u16;
        let height = (popup.viewport.round().max(1.0) * self.scale).ceil() as u16;
        if popup.px_w != width || popup.px_h != height {
            let shm = self.shm.as_ref().ok_or_else(|| io::Error::other("no wl_shm"))?;
            let mut frames = [None, None];
            for slot in &mut frames {
                let (buffer, mapped) = create_frame(shm, width, height, qh)?;
                *slot = Some(Frame { buffer, mapped, busy: false, stale: None });
            }
            popup.frames = frames;
            popup.px_w = width;
            popup.px_h = height;
        }
        self.paint_menu(index);
        Ok(())
    }

    fn paint_menu(&mut self, index: usize) {
        let Some(popup) = self.menu.get_mut(index) else {
            return;
        };
        let Some(frame) = popup.frames.iter_mut().flatten().find(|f| !f.busy) else {
            // Coalesce hover changes while the compositor owns both buffers.
            popup.repaint = true;
            return;
        };
        popup.repaint = false;
        let mapped = &frame.mapped;
        let width = popup.px_w as usize;
        let height = popup.px_h as usize;
        if width == 0 || height == 0 {
            return;
        }
        let pixels = unsafe { std::slice::from_raw_parts_mut(mapped.ptr, mapped.len) };
        {
            let painter = &self.painter;
            let mut canvas = SoftwareCanvas::new(
                pixels,
                width,
                height,
                self.scale,
                self.dpi,
                &mut self.software,
            );
            menu_view::paint_panel(
                &mut canvas,
                painter,
                &popup.menu,
                &popup.layout,
                popup.highlighted,
                popup.scroll,
                popup.viewport,
            );
        }
        presentation::map_buffer(
            &popup.surface, popup.surface_viewport.as_ref(),
            Size::new(popup.layout.size.width, popup.viewport), self.scale,
        );
        frame.busy = true;
        popup.surface.attach(Some(&frame.buffer), 0, 0);
        presentation::damage(&popup.surface, presentation::bounds(width, height));
        popup.surface.commit();
    }

    fn raise_menu_opened(&mut self) {
        let Some(popup) = self.menu.first_mut() else {
            return;
        };
        if popup.opened {
            return;
        }
        popup.opened = true;
        let widget = self.menu_widget;
        let source = self.menu_source;
        let mut menu = std::mem::replace(&mut popup.menu, Menu::new());
        let _ = self.with_host(|host, window| {
            host.menu_event(
                &mut MenuEvent::Opened {
                    widget,
                    source,
                    menu: &mut menu,
                },
                window,
            )
        });
        if let Some(popup) = self.menu.first_mut() {
            popup.menu = menu;
        }
    }

    fn menu_under_pointer(&self) -> Option<usize> {
        let surface = self.pointer_surface.as_ref()?;
        self.menu
            .iter()
            .position(|popup| popup.surface == *surface)
    }

    fn menu_hover(
        &mut self,
        index: usize,
        point: Point,
        qh: &QueueHandle<Self>,
    ) -> io::Result<()> {
        let (row, is_submenu) = match self.menu.get(index) {
            Some(popup) => {
                let row = menu_view::row_at(&popup.layout, Point::new(point.x, point.y + popup.scroll));
                let submenu = row.is_some_and(|row| {
                    menu_view::enabled_row(&popup.menu, &popup.layout, row)
                        && matches!(
                            popup
                                .layout
                                .rows
                                .get(row)
                                .and_then(|row| popup.menu.entries().get(row.entry)),
                            Some(MenuEntry::Submenu(_))
                        )
                });
                (row, submenu)
            }
            None => return Ok(()),
        };
        if is_submenu {
            let row = row.unwrap_or_default();
            let already = self
                .menu
                .get(index + 1)
                .is_some_and(|child| child.parent_row == Some(row));
            if !already {
                self.close_submenus(index);
                self.open_submenu(index, row, qh)?;
            }
        } else {
            self.close_submenus(index);
        }
        let changed = self
            .menu
            .get(index)
            .is_some_and(|popup| popup.highlighted != row);
        if changed {
            if let Some(popup) = self.menu.get_mut(index) {
                popup.highlighted = row;
            }
            self.paint_menu(index);
        }
        Ok(())
    }

    fn menu_move(&mut self, step: i32) {
        let Some(index) = self.menu.len().checked_sub(1) else {
            return;
        };
        let next = match self.menu.get(index) {
            Some(popup) => {
                menu_view::move_highlight(&popup.menu, &popup.layout, popup.highlighted, step)
            }
            None => return,
        };
        let changed = self
            .menu
            .get(index)
            .is_some_and(|popup| popup.highlighted != next);
        if changed {
            if let Some(popup) = self.menu.get_mut(index) {
                popup.highlighted = next;
            }
            self.paint_menu(index);
            self.scroll_to_row(index);
        }
    }

    fn scroll_to_row(&mut self, index: usize) {
        let target = match self.menu.get(index) {
            Some(popup) => {
                let Some(row) = popup
                    .highlighted
                    .and_then(|row| popup.layout.rows.get(row))
                else {
                    return;
                };
                menu_view::scroll_target(
                    row.rect.top,
                    row.rect.bottom,
                    popup.scroll,
                    popup.viewport,
                )
            }
            None => return,
        };
        let mut changed = false;
        if let Some(popup) = self.menu.get_mut(index) {
            if (target - popup.scroll).abs() > 0.5 {
                popup.scroll = target;
                changed = true;
            }
        }
        if changed {
            self.paint_menu(index);
        }
    }

    fn menu_scroll(&mut self, index: usize, delta: f32) {
        let Some(popup) = self.menu.get(index) else {
            return;
        };
        let max = (popup.layout.size.height - popup.viewport).max(0.0);
        let next = (popup.scroll + delta).clamp(0.0, max);
        if (next - popup.scroll).abs() > 0.5 {
            if let Some(popup) = self.menu.get_mut(index) {
                popup.scroll = next;
            }
            self.paint_menu(index);
        }
    }

    fn pointer_motion(&mut self, x: f32, y: f32) {
        self.pointer_pos = Point::new(x, y);
        let hovered = self.close_hover;
        let chrome = self.chrome_dip();
        if y < chrome {
            self.close_hover = self.close_hit(x, y);
            if self.in_content {
                self.in_content = false;
                self.dispatch(UiEvent::PointerLeave);
            }
        } else {
            self.close_hover = false;
            self.in_content = true;
            self.dispatch(UiEvent::PointerMove {
                pos: Point::new(x, y - chrome),
                buttons: self.buttons,
            });
        }
        self.chrome_dirty |= hovered != self.close_hover;
    }

    fn cancel_drop(&mut self) {
        if let Some(pending) = self.pending_drop.take() {
            pending.offer.destroy();
            let _ = self.with_host(|host, window| host.drag_leave(window));
        }
    }

    fn poll_drop(&mut self, now: Instant) {
        let Some(pending) = &mut self.pending_drop else {
            return;
        };
        match pending.reader.poll(now) {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => return self.cancel_drop(),
        }
        let pending = self.pending_drop.take().unwrap();
        let payload = parse_drop_text(&String::from_utf8_lossy(&pending.reader.bytes), pending.uri);
        let pos = pending.pos;
        // Only file drops need a copy for the fallback hook.
        let _ = self.with_host(|host, window| match payload {
            DragData::Files(paths) => {
                let effect = host.drag_drop(DragData::Files(paths.clone()), pos, window);
                if !effect.accepted() && !paths.is_empty() {
                    let paths = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    host.files_dropped(paths, window);
                }
            }
            text => {
                host.drag_drop(text, pos, window);
            }
        });
        if pending.offer.version() >= 3 {
            pending.offer.finish();
        }
        pending.offer.destroy();
    }

    fn drag_point(&self, x: f32, y: f32) -> Point {
        let chrome = self.chrome_dip();
        Point::new(x, (y - chrome).max(0.0))
    }

    fn drag_hint(&self) -> DragData {
        if self.drag_uri {
            DragData::Files(Vec::new())
        } else {
            DragData::Text(String::new())
        }
    }

    fn finish_hotkey_capture(&mut self, hotkey: Option<Hotkey>) {
        self.hotkey_capture = false;
        let _ = self.with_host(|host, window| host.hotkey_captured(hotkey, window));
    }

    fn start_tooltip(&mut self, text: &str, target: Rect, anchor: TooltipAnchor) {
        self.destroy_tooltip_popup();
        self.tooltip_text = Some(text.to_string());
        self.tooltip_target = target;
        self.tooltip_anchor = anchor;
        self.tooltip_due = Some(Instant::now() + Duration::from_millis(TOOLTIP_DWELL_MS));
        self.tooltip_hide_at = None;
    }

    fn hide_tooltip(&mut self) {
        self.tooltip_due = None;
        self.tooltip_hide_at = None;
        self.tooltip_text = None;
        self.destroy_tooltip_popup();
    }

    fn destroy_tooltip_popup(&mut self) {
        if let Some(tip) = self.tooltip_popup.take() {
            tip.popup.destroy();
            tip.xdg_surface.destroy();
            if let Some(viewport) = tip.surface_viewport {
                viewport.destroy();
            }
            tip.surface.destroy();
            tip.buffer.destroy();
        }
    }

    fn show_tooltip(&mut self, qh: &QueueHandle<Self>) {
        let Some(text) = self.tooltip_text.clone() else {
            return;
        };
        let (Some(compositor), Some(wm_base), Some(parent), Some(shm)) = (
            self.compositor.clone(),
            self.wm_base.clone(),
            self.xdg_surface.clone(),
            self.shm.clone(),
        ) else {
            return;
        };
        let scale = self.scale;
        let dpi = self.dpi;
        let max_width = TOOLTIP_MAX_WIDTH
            .min((self.size.width - TOOLTIP_PAD_X * 2.0).max(40.0))
            .max(40.0);
        let (text_size, lines) = {
            let mut scratch = [0u8; 4];
            let mut canvas =
                SoftwareCanvas::new(&mut scratch, 1, 1, scale, dpi, &mut self.software);
            tooltip_layout(&text, max_width, &mut canvas, &self.painter)
        };
        let size = Size::new(
            (text_size.width + TOOLTIP_PAD_X * 2.0).min(max_width).max(40.0),
            text_size.height + TOOLTIP_PAD_Y * 2.0,
        );
        let px_w = (size.width.round() * scale).ceil().clamp(1.0, u16::MAX as f32) as u16;
        let px_h = (size.height.round() * scale).ceil().clamp(1.0, u16::MAX as f32) as u16;

        let surface = compositor.create_surface(qh, ());
        let surface_viewport = self
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&surface, qh, ()));
        let xdg_surface = wm_base.get_xdg_surface(&surface, qh, TooltipTag);
        let positioner = wm_base.create_positioner(qh, TooltipTag);
        // The positioner works in surface-local (logical) coordinates; the
        // buffer below is `scale` times larger and mapped by the viewport.
        positioner.set_size(
            size.width.round().max(1.0) as i32,
            size.height.round().max(1.0) as i32,
        );
        let chrome = self.chrome_dip();
        let (ax, ay, aw, ah) = match self.tooltip_anchor {
            TooltipAnchor::Pointer(point) => (
                (point.x + 8.0).round() as i32,
                (point.y + chrome + 14.0).round() as i32,
                1,
                1,
            ),
            TooltipAnchor::Widget(rect) => (
                rect.left.round() as i32,
                (rect.top + chrome).round() as i32,
                rect.width().round().max(1.0) as i32,
                rect.height().round().max(1.0) as i32,
            ),
        };
        positioner.set_anchor_rect(ax, ay, aw, ah);
        positioner.set_anchor(xdg_positioner::Anchor::BottomLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_constraint_adjustment(
            (xdg_positioner::ConstraintAdjustment::FlipY
                | xdg_positioner::ConstraintAdjustment::FlipX
                | xdg_positioner::ConstraintAdjustment::SlideY)
                .bits(),
        );
        let popup = xdg_surface.get_popup(Some(&parent), &positioner, qh, TooltipTag);
        positioner.destroy();
        // Input-transparent: the owner keeps hover/focus under the tip.
        let region = compositor.create_region(qh, TooltipTag);
        surface.set_input_region(Some(&region));
        region.destroy();
        surface.commit();

        let Ok((buffer, mapped)) = create_frame(&shm, px_w, px_h, qh) else {
            popup.destroy();
            xdg_surface.destroy();
            surface.destroy();
            return;
        };
        self.tooltip_popup = Some(TooltipPopup {
            surface,
            xdg_surface,
            popup,
            surface_viewport,
            buffer,
            mapped,
            width_px: px_w,
            height_px: px_h,
            size,
            lines,
            configured: false,
        });
    }

    fn paint_tooltip(&mut self) {
        let Some(mut tip) = self.tooltip_popup.take() else {
            return;
        };
        if tip.configured {
            self.tooltip_popup = Some(tip);
            return;
        }
        tip.configured = true;
        let scale = self.scale;
        let dpi = self.dpi;
        let palette = *self.painter.palette();
        let (width, height) = (tip.width_px as usize, tip.height_px as usize);
        {
            let pixels =
                unsafe { std::slice::from_raw_parts_mut(tip.mapped.ptr, tip.mapped.len) };
            let mut canvas = SoftwareCanvas::new(pixels, width, height, scale, dpi, &mut self.software);
            let full = Rect::from_xywh(0.0, 0.0, tip.size.width, tip.size.height);
            self.painter.round_rect(&mut canvas, full, 4.0, palette.card);
            self.painter
                .round_rect_stroke(&mut canvas, full, 4.0, 1.0, palette.explicit_border);
            let style = self.painter.small();
            let line_height = canvas.measure_text("Ag", style).height;
            for (index, line) in tip.lines.iter().enumerate() {
                let rect = Rect::from_xywh(
                    TOOLTIP_PAD_X,
                    TOOLTIP_PAD_Y + index as f32 * line_height,
                    tip.size.width - TOOLTIP_PAD_X * 2.0,
                    line_height,
                );
                self.painter.text(
                    &mut canvas,
                    rect,
                    line,
                    style,
                    TextAlign::Left,
                    palette.text,
                );
            }
        }
        presentation::map_buffer(&tip.surface, tip.surface_viewport.as_ref(), tip.size, self.scale);
        tip.surface.attach(Some(&tip.buffer), 0, 0);
        presentation::damage(&tip.surface, presentation::bounds(tip.width_px as usize, tip.height_px as usize));
        tip.surface.commit();
        self.tooltip_popup = Some(tip);
        self.tooltip_hide_at = Some(Instant::now() + Duration::from_millis(TOOLTIP_HIDE_MS));
    }

    fn menu_activate(
        &mut self,
        index: usize,
        row: usize,
        qh: &QueueHandle<Self>,
    ) -> io::Result<()> {
        let action = match self.menu.get(index) {
            Some(popup) => {
                let Some(entry) = popup.layout.rows.get(row) else {
                    return Ok(());
                };
                match popup.menu.entries().get(entry.entry) {
                    Some(MenuEntry::Item(item)) if !item.is_disabled() => Some(Some(item.command)),
                    Some(MenuEntry::Submenu(submenu)) if !submenu.is_disabled() => Some(None),
                    _ => None,
                }
            }
            None => None,
        };
        match action {
            Some(Some(command)) => self.close_menu(Some(command)),
            Some(None) => self.open_submenu(index, row, qh)?,
            None => {}
        }
        Ok(())
    }

    fn menu_key(&mut self, code: KeyCode, ch: Option<char>, qh: &QueueHandle<Self>) -> bool {
        let Some(index) = self.menu.len().checked_sub(1) else {
            return false;
        };
        match code {
            KeyCode::Escape => self.close_menu(None),
            KeyCode::Up => self.menu_move(-1),
            KeyCode::Down => self.menu_move(1),
            KeyCode::Right | KeyCode::Enter => {
                if let Some(row) = self.menu.get(index).and_then(|popup| popup.highlighted) {
                    let _ = self.menu_activate(index, row, qh);
                }
            }
            KeyCode::Left => {
                if index > 0 {
                    self.close_submenus(index - 1);
                }
            }
            _ => {
                if let Some(ch) = ch {
                    let text = self.type_ahead.push(ch).to_lowercase();
                    let hit = self.menu.get(index).and_then(|popup| {
                        menu_view::type_ahead(
                            &popup.menu,
                            &popup.layout,
                            popup.highlighted,
                            &text,
                        )
                    });
                    if let Some(row) = hit {
                        if let Some(popup) = self.menu.get_mut(index) {
                            popup.highlighted = Some(row);
                        }
                        self.paint_menu(index);
                        self.scroll_to_row(index);
                    }
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Window handle
// ---------------------------------------------------------------------------

pub struct WindowHandle<'a> {
    state: &'a mut WindowState,
}

impl UiHost for WindowHandle<'_> {
    fn start_drag(&mut self, data: DragData) -> bool {
        self.state.start_drag(data)
    }

    fn set_tooltip(&mut self, target: Option<TooltipRequest<'_>>) {
        let Some(request) = target else {
            self.state.hide_tooltip();
            return;
        };
        if self.state.tooltip_text.as_deref() == Some(request.text)
            && self.state.tooltip_target == request.widget
        {
            self.state.tooltip_anchor = request.anchor;
            return;
        }
        self.state
            .start_tooltip(request.text, request.widget, request.anchor);
    }

    fn show_context_menu(&mut self, request: ContextMenuRequest<'_>) {
        self.state.queue_menu(MenuRequest {
            widget: Some(request.widget),
            menu: request.menu.clone(),
            anchor: request.anchor,
            source: request.source,
        });
    }

    fn clipboard_text(&mut self) -> Option<String> {
        self.state.read_clipboard()
    }

    fn copy_to_clipboard(&mut self, text: &str) {
        self.state.write_clipboard(text);
    }

    fn set_caret_rect(&mut self, rect: Option<Rect>) {
        self.state.set_caret(rect);
    }

    fn set_ime_active(&mut self, active: bool) {
        self.state.set_ime_active(active);
    }
}

impl WindowHandle<'_> {
    pub fn invalidate(&mut self, rect: Rect) {
        crate::platform::linux_common::invalidate(&mut self.state.dirty, rect, self.state.size);
        self.state.invalidations = self.state.invalidations.wrapping_add(1);
    }

    pub fn invalidate_all(&mut self) {
        let rect = self.state.full_rect();
        self.invalidate(rect);
    }

    pub fn invalidate_force(&mut self, rect: Rect) {
        self.invalidate(rect);
    }

    pub fn invalidate_all_force(&mut self) {
        self.invalidate_all();
    }

    pub fn size(&self) -> Size {
        self.state.size
    }

    pub fn start_drag(&mut self, data: DragData) -> bool {
        self.state.start_drag(data)
    }

    pub fn set_system_drag_enabled(&mut self, enabled: bool) {
        self.state.system_drag = enabled;
    }

    pub fn system_drag_enabled(&self) -> bool {
        self.state.system_drag
    }

    pub fn hwnd(&self) -> isize {
        0
    }

    pub fn is_foreground(&self) -> bool {
        self.state.active
    }

    pub fn dpi(&self) -> f32 {
        self.state.dpi
    }

    pub fn scale(&self) -> f32 {
        self.state.scale
    }

    pub fn set_animation_timer(&mut self, interval: Option<Duration>) {
        let interval = interval.map(|period| period.max(Duration::from_millis(1)));
        self.state.animation = interval;
        self.state.next_timer = interval.map(|period| Instant::now() + period);
    }

    pub fn set_cursor(&mut self, cursor: Cursor) {
        self.state.cursor = cursor;
    }

    pub fn tooltip_visible(&self) -> bool {
        self.state.tooltip_popup.is_some()
    }

    pub fn menu_active(&self) -> bool {
        !self.state.menu.is_empty()
    }

    pub fn is_menu_open(&self) -> bool {
        !self.state.menu.is_empty()
    }

    pub fn active_menu_widget(&self) -> Option<WidgetId> {
        self.state.menu_widget
    }

    pub fn active_menu_source(&self) -> Option<MenuSource> {
        self.state.menu.first().map(|_| self.state.menu_source)
    }

    pub fn open_menu(&mut self, widget: WidgetId, menu: Menu, anchor: Point, _avoid: Option<Rect>) {
        self.state.queue_menu(MenuRequest {
            widget: Some(widget),
            menu,
            anchor,
            source: MenuSource::Programmatic,
        });
    }

    pub fn menu_click(&mut self, widget: WidgetId, command: u32) -> bool {
        self.state.pending_click = Some((widget, command));
        true
    }

    pub fn set_menu_bar(&mut self, menu_bar: Option<MenuBarModel>) {
        self.state.menu_bar = menu_bar;
    }

    pub fn menu_bar(&self) -> Option<&MenuBarModel> {
        self.state.menu_bar.as_ref()
    }

    pub fn menu_bar_installed(&self) -> bool {
        false
    }

    pub fn edit_menu_bar(&mut self, edit: impl FnOnce(&mut MenuBarModel) -> bool) -> bool {
        match self.state.menu_bar.as_mut() {
            Some(menu_bar) => edit(menu_bar),
            None => false,
        }
    }

    pub fn dismiss_menu(&mut self) {
        self.state.dismiss_menu();
    }

    pub fn edit_open_menu(&mut self, _edit: impl FnOnce(&mut Menu)) -> bool {
        false
    }

    pub fn dismiss_context_menu(&mut self) {
        self.state.dismiss_menu();
    }

    pub fn show_color_window(&mut self, initial: Rgba, allow_alpha: bool) -> DialogId {
        self.show_dialog(crate::dialog::ColorWindow::new(initial).allow_alpha(allow_alpha))
    }

    pub fn show_dialog(&mut self, dialog: impl Into<Dialog>) -> DialogId {
        let dialog = dialog.into();
        let id = DialogId(self.state.next_dialog_id.max(1));
        self.state.next_dialog_id = self.state.next_dialog_id.wrapping_add(1).max(1);
        // A popup menu would stay above the dialog; close it.
        self.state.close_menu(None);
        self.state.repeat.cancel();
        self.state.hide_tooltip();
        let modal = dialog.modal();
        let canceled = dialog.canceled_result();
        let theme = self.state.theme.clone();
        let dark = self.state.dark;
        // A modal dialog is transient for the owner through xdg-foreign v2;
        // a parallel dialog gets no parent (like the X11 host).
        let parent = if modal {
            self.state
                .export_handle
                .clone()
                .map(crate::dialog::DialogParent::Wayland)
        } else {
            None
        };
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
                let result = dialog::show(&dialog, parent, modal, &theme, dark);
                queue.post(dialog::DialogDone { id, modal, result });
            });
        if spawned.is_err() {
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

    pub fn set_tray_icon(&mut self, tray: Option<TrayIcon>) {
        let _ = self.set_tray_icon_at(0, tray);
    }

    pub fn set_tray_icon_at(&mut self, id: u32, tray: Option<TrayIcon>) -> bool {
        match tray {
            Some(tray) => {
                let app_id = self.state.app_id.clone().unwrap_or_default();
                // StatusNotifierItem's WindowId is an X11 concept; Wayland
                // has no window id to publish.
                self.state.tray.set(id, &tray, 0, &app_id)
            }
            None => self.state.tray.remove(id),
        }
    }

    pub fn tray_icon_visible(&self) -> bool {
        self.state.tray.visible()
    }

    pub fn register_notification_shortcut(&self, _display_name: &str) -> bool {
        false
    }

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

    pub fn show_tray_balloon(&mut self, title: &str, text: &str, icon: MessageIcon) -> bool {
        let app_name = self.state.app_id.clone().unwrap_or_default();
        self.state
            .notifications
            .show(&app_name, None, title, text, urgency_for(icon), false, None)
            .is_some()
    }

    pub fn show_tray_balloon_on(
        &mut self,
        id: u32,
        title: &str,
        text: &str,
        icon: MessageIcon,
    ) -> bool {
        if id == 0 {
            self.show_tray_balloon(title, text, icon)
        } else {
            false
        }
    }

    pub fn register_hotkey(&mut self, _hotkey: Hotkey) -> bool {
        false
    }

    pub fn registered_hotkeys(&self) -> Vec<Hotkey> {
        Vec::new()
    }

    pub fn registered_window_hotkeys(&self) -> &[(Hotkey, u32)] {
        &self.state.window_hotkeys
    }

    pub fn unregister_hotkey(&mut self, _hotkey: Hotkey) -> bool {
        false
    }

    /// Window shortcuts are matched by the host's key handler; no compositor
    /// grab is involved (Wayland has none for ordinary clients).
    pub fn register_window_hotkey(&mut self, hotkey: Hotkey, command: u32) -> bool {
        if command == 0 {
            return false;
        }
        if !self
            .state
            .window_hotkeys
            .iter()
            .any(|(registered, _)| *registered == hotkey)
        {
            self.state.window_hotkeys.push((hotkey, command));
        }
        true
    }

    pub fn unregister_window_hotkey(&mut self, hotkey: Hotkey) -> bool {
        let before = self.state.window_hotkeys.len();
        self.state
            .window_hotkeys
            .retain(|(registered, _)| *registered != hotkey);
        before != self.state.window_hotkeys.len()
    }

    pub fn clear_window_hotkeys(&mut self) {
        self.state.window_hotkeys.clear();
    }

    pub fn window_hotkeys(&self) -> Vec<(Hotkey, u32)> {
        self.state.window_hotkeys.clone()
    }

    pub fn menu_hotkeys(&self) -> Vec<(Hotkey, u32)> {
        Vec::new()
    }

    pub fn begin_hotkey_capture(&mut self) {
        self.state.hotkey_capture = true;
    }

    pub fn cancel_hotkey_capture(&mut self) {
        if self.state.hotkey_capture {
            self.state.finish_hotkey_capture(None);
        }
    }

    pub fn hotkey_capture_active(&self) -> bool {
        self.state.hotkey_capture
    }

    /// Always `false`: non-Windows editors are painted, not native.
    pub fn edit_active(&self) -> bool {
        false
    }

    pub fn end_edit(&mut self) {}

    pub fn a11y_refresh(&mut self) {
        if self.state.a11y.active() {
            self.state.a11y_dirty = true;
        }
    }

    pub fn a11y_focus(&mut self, _id: Option<WidgetId>) {
        if self.state.a11y.active() {
            self.state.a11y_dirty = true;
        }
    }

    pub fn a11y_announce(&mut self, text: impl Into<String>) {
        self.state.a11y.announce(text.into(), false);
    }

    pub fn a11y_announce_with(
        &mut self,
        text: impl Into<String>,
        priority: AnnouncementPriority,
    ) {
        let assertive = matches!(priority, AnnouncementPriority::Assertive);
        self.state.a11y.announce(text.into(), assertive);
    }

    pub fn copy_text(&mut self, text: &str) -> bool {
        self.state.write_clipboard(text)
    }

    pub fn invalidations(&self) -> u64 {
        self.state.invalidations
    }

    pub fn flush(&mut self) {
        if let Some(connection) = &self.state.connection {
            let _ = connection.flush();
        }
    }

    pub fn resync_overlay(&mut self) {}

    pub fn raise(&mut self) {}

    pub fn exposed(&self) -> bool {
        self.state.visible
    }

    pub fn visible_pieces(&self) -> usize {
        1
    }

    pub fn request_close(&mut self) {
        self.state.request_close();
    }

    pub fn hide(&mut self) {
        self.state.visible = false;
        self.state.configured = false;
        self.state.repeat.cancel();
        self.state.caret_next = None;
        self.state.frame_callback = None;
        self.state.hide_tooltip();
        self.state.dismiss_menu();
        if let Some(surface) = self.state.surface.as_ref() {
            surface.attach(None::<&wl_buffer::WlBuffer>, 0, 0);
            surface.commit();
        }
    }

    pub fn minimize(&mut self) {
        if let Some(toplevel) = self.state.toplevel.as_ref() {
            toplevel.set_minimized();
            self.state.visual = WindowVisualState::Minimized;
        }
    }

    pub fn maximize(&mut self) {
        if let Some(toplevel) = self.state.toplevel.as_ref() {
            toplevel.set_maximized();
            self.state.visual = WindowVisualState::Maximized;
        }
    }

    pub fn restore(&mut self) {
        if let Some(toplevel) = self.state.toplevel.as_ref() {
            toplevel.unset_maximized();
            self.state.visual = WindowVisualState::Normal;
        }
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
        Point::new(0.0, 0.0)
    }

    pub fn show(&mut self) {
        if !self.state.visible && let Some(surface) = &self.state.surface {
            // Unmapping resets xdg_surface. A new empty commit must precede the buffer.
            surface.commit();
        }
        self.state.visible = true;
        self.invalidate_all();
    }

    pub fn set_title(&mut self, title: &str) {
        self.state.title = title.to_string();
        if let Some(toplevel) = self.state.toplevel.as_ref() {
            toplevel.set_title(title.to_string());
        }
    }

    pub fn set_theme(&mut self, settings: ThemeSettings, dark: bool) {
        self.state.painter.set_theme(&settings, dark);
        self.invalidate_all();
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.state.painter.set_palette(palette);
        self.invalidate_all();
    }

    pub fn palette(&self) -> &Palette {
        self.state.painter.palette()
    }

    pub fn quit(&mut self, code: i32) {
        self.state.exit_code = code;
        self.state.running = false;
    }
}

#[cfg(feature = "custom-backend")]
impl raw_window_handle::HasWindowHandle for WindowHandle<'_> {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        Err(raw_window_handle::HandleError::Unavailable)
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
// Input mapping
// ---------------------------------------------------------------------------

const EVDEV_ESC: u32 = 1;

/// US-layout letter index (`a` = 0) for an evdev keycode.
const fn letter_index(code: u32) -> Option<u8> {
    Some(match code {
        16 => 16, // q
        17 => 22, // w
        18 => 4,  // e
        19 => 17, // r
        20 => 19, // t
        21 => 24, // y
        22 => 20, // u
        23 => 8,  // i
        24 => 14, // o
        25 => 15, // p
        30 => 0,  // a
        31 => 18, // s
        32 => 3,  // d
        33 => 5,  // f
        34 => 6,  // g
        35 => 7,  // h
        36 => 9,  // j
        37 => 10, // k
        38 => 11, // l
        44 => 25, // z
        45 => 23, // x
        46 => 2,  // c
        47 => 21, // v
        48 => 1,  // b
        49 => 13, // n
        50 => 12, // m
        _ => return None,
    })
}

fn key_code(code: u32) -> Option<KeyCode> {
    Some(match code {
        14 => KeyCode::Backspace,
        15 => KeyCode::Tab,
        28 | 96 => KeyCode::Enter,
        EVDEV_ESC => KeyCode::Escape,
        57 => KeyCode::Space,
        105 => KeyCode::Left,
        106 => KeyCode::Right,
        103 => KeyCode::Up,
        108 => KeyCode::Down,
        102 => KeyCode::Home,
        107 => KeyCode::End,
        104 => KeyCode::PageUp,
        109 => KeyCode::PageDown,
        110 => KeyCode::Insert,
        111 => KeyCode::Delete,
        59..=68 => KeyCode::Function((code - 59 + 1) as u8),
        87 => KeyCode::Function(11),
        88 => KeyCode::Function(12),
        2..=11 => KeyCode::Digit(((code - 1) % 10) as u8),
        // The US punctuation keys keep their Windows OEM virtual-key codes so
        // shortcuts written against them work on every backend.
        12 => KeyCode::Other(0xBD),
        13 => KeyCode::Other(0xBB),
        26 => KeyCode::Other(0xDB),
        27 => KeyCode::Other(0xDD),
        39 => KeyCode::Other(0xBA),
        40 => KeyCode::Other(0xDE),
        41 => KeyCode::Other(0xC0),
        43 => KeyCode::Other(0xDC),
        51 => KeyCode::Other(0xBC),
        52 => KeyCode::Other(0xBE),
        53 => KeyCode::Other(0xBF),
        _ => return letter_index(code).map(KeyCode::Letter),
    })
}

fn char_for(code: u32, shift: bool) -> Option<char> {
    let pair = |plain: char, shifted: char| Some(if shift { shifted } else { plain });
    match code {
        57 => Some(' '),
        2..=11 => {
            const PLAIN: [char; 10] = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'];
            const SHIFTED: [char; 10] = ['!', '@', '#', '$', '%', '^', '&', '*', '(', ')'];
            Some(if shift {
                SHIFTED[(code - 2) as usize]
            } else {
                PLAIN[(code - 2) as usize]
            })
        }
        12 => pair('-', '_'),
        13 => pair('=', '+'),
        26 => pair('[', '{'),
        27 => pair(']', '}'),
        39 => pair(';', ':'),
        40 => pair('\'', '"'),
        41 => pair('`', '~'),
        43 => pair('\\', '|'),
        51 => pair(',', '<'),
        52 => pair('.', '>'),
        53 => pair('/', '?'),
        _ => letter_index(code).map(|index| {
            let base = b'a' + index;
            (if shift { base - 32 } else { base }) as char
        }),
    }
}

/// US fallback when the seat does not supply an XKB keymap.
fn wire_key(evdev: u32, shift: bool) -> Option<(KeyCode, Option<char>)> {
    Some((key_code(evdev)?, char_for(evdev, shift)))
}

/// Modifier keys carry no [`KeyCode`]; the handlers track them separately.
fn is_modifier_evdev(evdev: u32) -> bool {
    matches!(evdev, 29 | 42 | 54 | 56 | 58 | 97 | 100 | 125 | 126)
}

fn hotkey_modifiers(state: &WindowState) -> HotkeyModifiers {
    HotkeyModifiers {
        ctrl: state.modifiers & 4 != 0,
        shift: state.modifiers & 1 != 0,
        alt: state.modifiers & 8 != 0,
        win: state.modifiers & 64 != 0,
    }
}

/// First command whose chord matches `vk` and the exact modifier state.
fn hotkey_command(hotkeys: &[(Hotkey, u32)], vk: u16, modifiers: HotkeyModifiers) -> Option<u32> {
    hotkeys
        .iter()
        .find(|(hotkey, _)| hotkey.vk == vk && hotkey.modifiers == modifiers)
        .map(|(_, command)| *command)
}

fn urgency_for(icon: MessageIcon) -> Urgency {
    match icon {
        MessageIcon::Error => Urgency::Critical,
        _ => Urgency::Normal,
    }
}

fn modifiers(state: &WindowState) -> PointerModifiers {
    PointerModifiers {
        ctrl: state.modifiers & 4 != 0,
        shift: state.modifiers & 1 != 0,
    }
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

impl Dispatch<wl_registry::WlRegistry, ()> for WindowState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::GlobalRemove { name } = event {
            if let Some(i) = state.outputs.iter().position(|o| o.name == name) {
                let output = state.outputs.remove(i);
                if output.proxy.version() >= 3 {
                    output.proxy.release();
                }
                state.update_output();
            }
            return;
        }
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" if state.compositor.is_none() => {
                state.compositor = Some(registry.bind(name, version.min(4), qh, ()));
            }
            "wp_cursor_shape_manager_v1" if state.input.manager.is_none() => {
                state.input.manager = Some(registry.bind(name, 1, qh, ()));
            }
            "wl_shm" if state.shm.is_none() => {
                state.shm = Some(registry.bind(name, 1, qh, ()));
            }
            "xdg_wm_base" if state.wm_base.is_none() => {
                state.wm_base = Some(registry.bind(name, 1, qh, ()));
            }
            "wl_seat" if state.seat.is_none() => {
                state.seat = Some(registry.bind(name, version.min(7), qh, ()));
                state.ensure_text_input(qh);
            }
            "wl_output" => state.outputs.push(presentation::Output {
                name,
                proxy: registry.bind(name, version.min(3), qh, ()),
                entered: false,
                factor: 1,
                pixels: Size::new(1280.0, 800.0),
            }),
            "zwp_text_input_manager_v3" if state.text_input_manager_v3.is_none() => {
                state.text_input_manager_v3 = Some(registry.bind(name, 1, qh, ()));
                state.ensure_text_input(qh);
            }
            "zwp_text_input_manager_v1" if state.text_input_manager_v1.is_none() => {
                state.text_input_manager_v1 = Some(registry.bind(name, 1, qh, ()));
                state.ensure_text_input(qh);
            }
            "wp_fractional_scale_manager_v1" if state.fractional_manager.is_none() => {
                state.fractional_manager = Some(registry.bind(name, 1, qh, ()));
            }
            "wp_viewporter" if state.viewporter.is_none() => {
                state.viewporter = Some(registry.bind(name, 1, qh, ()));
            }
            "zxdg_exporter_v2" if state.exporter.is_none() => {
                state.exporter = Some(registry.bind(name, 1, qh, ()));
            }
            "zxdg_importer_v2" if state.importer.is_none() => {
                state.importer = Some(registry.bind(name, 1, qh, ()));
            }
            "wl_data_device_manager" if state.data_manager.is_none() => {
                state.data_manager = Some(registry.bind(name, version.min(3), qh, ()));
                state.ensure_data_device(qh);
            }
            "zxdg_decoration_manager_v1" if state.decoration_manager.is_none() => {
                state.decoration_manager = Some(registry.bind(name, 1, qh, ()));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_compositor::WlCompositor,
        _event: <wl_compositor::WlCompositor as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm::WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm_pool::WlShmPool,
        _event: <wl_shm_pool::WlShmPool as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for WindowState {
    fn event(
        state: &mut Self,
        buffer: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            for slot in state.buffers.iter_mut() {
                if let Some(frame) = slot
                    && frame.buffer == *buffer
                {
                    frame.busy = false;
                    return;
                }
            }
            for (index, popup) in state.menu.iter_mut().enumerate() {
                if let Some(frame) = popup.frames.iter_mut().flatten().find(|f| f.buffer == *buffer) {
                    frame.busy = false;
                    if popup.repaint {
                        state.paint_menu(index);
                    }
                    return;
                }
            }
        }
    }
}

impl Dispatch<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        _event: <wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for WindowState {
    fn event(
        state: &mut Self,
        _proxy: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            if scale > 0 && state.viewport.is_some() {
                state.preferred_scale = Some(fractional_scale(scale));
                state.update_output();
            }
        }
    }
}

impl Dispatch<wp_viewporter::WpViewporter, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_viewporter::WpViewporter,
        _event: <wp_viewporter::WpViewporter as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewport::WpViewport, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_viewport::WpViewport,
        _event: <wp_viewport::WpViewport as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _event: <zwp_text_input_manager_v3::ZwpTextInputManagerV3 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for WindowState {
    fn event(
        state: &mut Self,
        _proxy: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { surface } => {
                if state.surface.as_ref() == Some(&surface) {
                    state.text_input_enter();
                }
            }
            zwp_text_input_v3::Event::Leave { .. } => state.text_input_leave(),
            zwp_text_input_v3::Event::PreeditString {
                text, cursor_begin, ..
            } => state.text_input.v3_preedit(text, cursor_begin),
            zwp_text_input_v3::Event::CommitString { text } => {
                state.text_input.v3_commit(text);
            }
            zwp_text_input_v3::Event::DeleteSurroundingText {
                before_length,
                after_length,
            } => state.text_input.v3_delete(before_length, after_length),
            zwp_text_input_v3::Event::Done { serial } => {
                if state.text_enabled && state.text_input.focused() {
                    let requests = state.text_input.v3_done(serial, state.text_commits);
                    state.apply_text_input(requests);
                } else {
                    state.text_input.reset_pending();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zwp_text_input_manager_v1::ZwpTextInputManagerV1, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &zwp_text_input_manager_v1::ZwpTextInputManagerV1,
        _event: <zwp_text_input_manager_v1::ZwpTextInputManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_v1::ZwpTextInputV1, ()> for WindowState {
    fn event(
        state: &mut Self,
        _proxy: &zwp_text_input_v1::ZwpTextInputV1,
        event: zwp_text_input_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v1::Event::Enter { surface } => {
                if state.surface.as_ref() == Some(&surface) {
                    state.text_input_enter();
                }
            }
            zwp_text_input_v1::Event::Leave => state.text_input_leave(),
            zwp_text_input_v1::Event::PreeditCursor { index } => {
                state.text_input.v1_preedit_cursor(index);
            }
            zwp_text_input_v1::Event::PreeditString { text, commit, .. } => {
                let requests = state.text_input.v1_preedit(text, commit);
                state.apply_text_input(requests);
            }
            zwp_text_input_v1::Event::CommitString { text, .. } => {
                let requests = state.text_input.v1_commit(text);
                state.apply_text_input(requests);
            }
            zwp_text_input_v1::Event::DeleteSurroundingText { index, length } => {
                let requests = state.text_input.v1_delete(index, length);
                state.apply_text_input(requests);
            }
            // `keysym` is for keys the input method did not handle; the raw
            // `wl_keyboard` stream already covers them. Styling, language and
            // panel-state events do not map onto the painted editor.
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for WindowState {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            let WEnum::Value(capabilities) = capabilities else {
                return;
            };
            if capabilities.contains(wl_seat::Capability::Keyboard) {
                state.keyboard.get_or_insert_with(|| seat.get_keyboard(qh, ()));
            } else if let Some(keyboard) = state.keyboard.take() {
                state.repeat.cancel();
                state.layout = None;
                state.modifiers = 0;
                if keyboard.version() >= 3 {
                    keyboard.release();
                }
            }
            state.pointer_devices(seat, capabilities, qh);
            state.ensure_data_device(qh);
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for WindowState {
    fn event(
        state: &mut Self,
        _keyboard: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                state.repeat.cancel();
                state.layout = match format {
                    WEnum::Value(wl_keyboard::KeymapFormat::XkbV1) => {
                        keyboard::Layout::read(fd.into(), size)
                    }
                    _ => None,
                };
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => state.repeat.configure(rate, delay),
            wl_keyboard::Event::Modifiers {
                mods_depressed, mods_latched, mods_locked, group, ..
            } => {
                state.modifiers = match &mut state.layout {
                    Some(layout) => layout.update(mods_depressed, mods_latched, mods_locked, group),
                    None => mods_depressed | mods_latched | mods_locked,
                };
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                // A menu popup holds the keyboard grab while it is open; the
                // window itself is still the active one, so only the main
                // surface gaining the keyboard is a focus gain.
                let main = state.surface.as_ref() == Some(&surface);
                if main && !state.active {
                    state.active = true;
                    state.caret_on = true;
                    state.caret_next = state.caret.map(|_| Instant::now() + Duration::from_millis(530));
                    state.dispatch(UiEvent::Focus(true));
                    let _ = state.with_host(|host, window| host.activated(true, window));
                }
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                state.repeat.cancel();
                if let Some(layout) = &mut state.layout {
                    layout.reset_compose();
                }
                // The main surface loses the keyboard to its own popup when a
                // menu opens; that is not a window focus loss.
                let main = state.surface.as_ref() == Some(&surface);
                if main && !state.menus_open() && state.active {
                    state.active = false;
                    state.caret_on = false;
                    state.caret_next = None;
                    state.modifiers = 0;
                    state.alt_tap_pending = false;
                    state.hide_tooltip();
                    if std::mem::take(&mut state.alt_underlines) {
                        state.dispatch(UiEvent::Alt(false));
                    }
                    state.dispatch(UiEvent::Focus(false));
                    let _ = state.with_host(|host, window| host.activated(false, window));
                }
            }
            wl_keyboard::Event::Key {
                serial,
                key,
                state: key_state,
                ..
            } => {
                state.last_serial = serial;
                match key_state {
                    WEnum::Value(wl_keyboard::KeyState::Released) => state.repeat.release(key),
                    WEnum::Value(wl_keyboard::KeyState::Pressed) if !is_modifier_evdev(key) => {
                        state.repeat.cancel();
                    }
                    _ => {}
                }
                handle_key(state, key, key_state, false, _qh);
            }
            _ => {}
        }
    }
}

fn handle_key(
    state: &mut WindowState,
    key: u32,
    key_state: WEnum<wl_keyboard::KeyState>,
    repeat: bool,
    qh: &QueueHandle<WindowState>,
) {
    if state.modal_dialogs > 0 {
        return;
    }
    let (ctrl, shift, alt) = (
        state.modifiers & 4 != 0,
        state.modifiers & 1 != 0,
        state.modifiers & 8 != 0,
    );
    let evdev = key;
    let alt_key = matches!(evdev, 56 | 100);
    match key_state {
        WEnum::Value(wl_keyboard::KeyState::Pressed) => {
            // Modifier keys have no KeyCode; Alt bookkeeping runs
            // before the key table (the Windows SYSKEY rule).
            if alt_key {
                state.alt_tap_pending = true;
                return;
            }
            if is_modifier_evdev(evdev) {
                return;
            }
            state.alt_tap_pending = false;
            if std::mem::take(&mut state.alt_underlines) {
                state.dispatch(UiEvent::Alt(false));
            }
            // Shortcut capture consumes every non-modifier key.
            if state.hotkey_capture {
                if evdev == 1 {
                    state.finish_hotkey_capture(None);
                } else if let Some((code, _)) = keyboard::translate(&mut state.layout, key, shift, false) {
                    let vk = code.to_vk().unwrap_or(0);
                    let hotkey = Hotkey::from_vk(hotkey_modifiers(state), vk);
                    if hotkey.is_global_safe() {
                        state.finish_hotkey_capture(Some(hotkey));
                    }
                }
                return;
            }
            let Some((code, ch)) = keyboard::translate(&mut state.layout, key, shift, !ctrl && !alt) else {
                return;
            };
            let vk = code.to_vk().unwrap_or(0);
            // Window accelerators win over the focused widget.
            if let Some(command) =
                hotkey_command(&state.window_hotkeys, vk, hotkey_modifiers(state))
            {
                let _ = state.with_host(|host, window| {
                    host.menu_bar_command(command, window)
                });
                return;
            }
            let event = KeyEvent {
                code,
                vk,
                ctrl,
                shift,
                alt,
                repeat,
            };
            if !repeat && state.layout.as_ref().is_none_or(|layout| layout.repeats(key)) {
                state.repeat.press(key, Instant::now());
            }
            if state.menus_open() {
                state.menu_key(code, ch, qh);
                return;
            }
            state.dispatch(UiEvent::Key(event));
            if let Some(ch) = ch {
                if !ctrl && !alt {
                    state.dispatch(UiEvent::Char(ch));
                }
            }
        }
        WEnum::Value(wl_keyboard::KeyState::Released) => {
            if alt_key {
                // A bare Alt release turns the access-key
                // underlines on; a chord cleared the tap first.
                if state.alt_tap_pending {
                    state.alt_tap_pending = false;
                    if !state.alt_underlines {
                        state.alt_underlines = true;
                        state.dispatch(UiEvent::Alt(true));
                    }
                }
                return;
            }
            let Some((code, _)) = keyboard::translate(&mut state.layout, key, shift, false) else {
                return;
            };
            let vk = code.to_vk().unwrap_or(0);
            state.dispatch(UiEvent::KeyUp(KeyEvent {
                code,
                vk,
                ctrl,
                shift,
                alt,
                repeat: false,
            }));
        }
        _ => {}
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for WindowState {
    fn event(
        state: &mut Self,
        _pointer: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // A modal dialog (its own window/connection) owns the session: the
        // owner drops pointer input until the result arrives.
        if state.modal_dialogs > 0 {
            return;
        }
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                state.input.enter(serial);
                state.pointer_surface = Some(surface);
                let point = Point::new(surface_x as f32, surface_y as f32);
                if let Some(index) = state.menu_under_pointer() {
                    state.pointer_pos = point;
                    let _ = state.menu_hover(index, point, _qh);
                } else {
                    state.pointer_motion(point.x, point.y);
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                let point = Point::new(surface_x as f32, surface_y as f32);
                if let Some(index) = state.menu_under_pointer() {
                    state.pointer_pos = point;
                    let _ = state.menu_hover(index, point, _qh);
                } else {
                    state.pointer_motion(point.x, point.y);
                }
            }
            wl_pointer::Event::Leave { .. } => {
                state.input.leave();
                state.hide_tooltip();
                if state.menu_under_pointer().is_none() {
                    state.chrome_dirty |= std::mem::take(&mut state.close_hover);
                    state.in_content = false;
                    state.dispatch(UiEvent::PointerLeave);
                }
                state.pointer_surface = None;
            }
            wl_pointer::Event::Button {
                time,
                serial,
                button,
                state: button_state,
                ..
            } => {
                state.last_serial = serial;
                state.pointer_kind(crate::event::PointerKind::Mouse);
                let button = match button {
                    0x110 => Some(MouseButton::Left),
                    0x111 => Some(MouseButton::Right),
                    0x112 => Some(MouseButton::Middle),
                    other => Some(MouseButton::Other((other & 0xffff) as u16)),
                };
                let Some(button) = button else {
                    return;
                };
                let bit = match button {
                    MouseButton::Left => 1,
                    MouseButton::Right => 2,
                    MouseButton::Middle => 4,
                    MouseButton::Other(_) => 8,
                };
                let modifiers = modifiers(state);
                let (x, y) = (state.pointer_pos.x, state.pointer_pos.y);
                if let Some(index) = state.menu_under_pointer() {
                    if matches!(button_state, WEnum::Value(wl_pointer::ButtonState::Pressed)) {
                        let row = state
                            .menu
                            .get(index)
                            .and_then(|popup| menu_view::row_at(&popup.layout, Point::new(x, y + popup.scroll)));
                        if let Some(row) = row {
                            if state.menu.get(index).is_some_and(|popup| {
                                menu_view::enabled_row(&popup.menu, &popup.layout, row)
                            }) {
                                let _ = state.menu_activate(index, row, _qh);
                            }
                        }
                    }
                    return;
                }
                let chrome = state.chrome_dip();
                match button_state {
                    WEnum::Value(wl_pointer::ButtonState::Pressed) => {
                        state.pointer_press_serial = Some(serial);
                        state.alt_tap_pending = false;
                        if std::mem::take(&mut state.alt_underlines) {
                            state.dispatch(UiEvent::Alt(false));
                        }
                        if button == MouseButton::Left && !state.server_decorated
                            && state.visual == WindowVisualState::Normal
                            && let Some(edge) = pointer::resize_edge(state.pointer_pos, state.total)
                            && let (Some(seat), Some(top)) = (&state.seat, &state.toplevel)
                        {
                            top.resize(seat, serial, edge);
                            return;
                        }
                        if y < chrome {
                            if state.close_hit(x, y) {
                                state.request_close();
                            } else if let (Some(seat), Some(toplevel)) =
                                (state.seat.as_ref(), state.toplevel.as_ref())
                            {
                                toplevel._move(seat, serial);
                            }
                            return;
                        }
                        state.buttons |= bit;
                        let pos = Point::new(x, y - chrome);
                        state.dispatch(UiEvent::PointerDown { pos, button, modifiers });
                        if state.input.double_click(time, pos, button) {
                            state.dispatch(UiEvent::PointerDoubleClick { pos, button });
                        }
                    }
                    WEnum::Value(wl_pointer::ButtonState::Released) => {
                        state.pointer_press_serial = None;
                        if state.buttons & bit == 0 {
                            return;
                        }
                        state.buttons &= !bit;
                        state.dispatch(UiEvent::PointerUp {
                            pos: Point::new(x, y - chrome),
                            button,
                            modifiers,
                        });
                    }
                    _ => {}
                }
            }
            wl_pointer::Event::Axis { axis, value, .. } => {
                if let Some(index) = state.menu_under_pointer() {
                    let delta = -value as f32 / 10.0 * wheel_lines();
                    state.menu_scroll(index, delta * 20.0);
                    return;
                }
                let (x, y) = (state.pointer_pos.x, state.pointer_pos.y);
                let chrome = state.chrome_dip();
                if y < chrome {
                    return;
                }
                let delta = -value as f32 / 10.0 * wheel_lines();
                let (delta_x, delta_y) = match axis {
                    WEnum::Value(wl_pointer::Axis::VerticalScroll) => (0.0, delta),
                    WEnum::Value(wl_pointer::Axis::HorizontalScroll) => (delta, 0.0),
                    _ => (0.0, 0.0),
                };
                if delta_x != 0.0 || delta_y != 0.0 {
                    state.dispatch(UiEvent::Wheel {
                        pos: Point::new(x, y - chrome),
                        delta_x,
                        delta_y,
                    });
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_data_device_manager::WlDataDeviceManager,
        _event: <wl_data_device_manager::WlDataDeviceManager as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for WindowState {
    fn event(
        state: &mut Self,
        _device: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { .. } => state.pending_mimes.clear(),
            wl_data_device::Event::Selection { id } => {
                if let Some(previous) = state.clipboard_offer.take() {
                    previous.destroy();
                }
                state.clipboard_mimes = std::mem::take(&mut state.pending_mimes);
                state.clipboard_offer = id;
            }
            wl_data_device::Event::Enter {
                serial, x, y, id, ..
            } => {
                state.cancel_drop();
                state.drag_offer = None;
                state.drag_mimes = std::mem::take(&mut state.pending_mimes);
                let Some(offer) = id else {
                    return;
                };
                let Some((uri, mime)) = drag_mime_for(&state.drag_mimes) else {
                    // Neither a file list nor text: refuse the offer so the
                    // source can finish instead of waiting.
                    offer.destroy();
                    return;
                };
                state.drag_uri = uri;
                state.drag_mime = Some(mime.to_string());
                state.drag_pos = state.drag_point(x as f32, y as f32);
                state.drag_entered = true;
                offer.accept(serial, Some(mime.to_string()));
                if offer.version() >= 3 {
                    offer.set_actions(
                        wl_data_device_manager::DndAction::Copy,
                        wl_data_device_manager::DndAction::Copy,
                    );
                }
                state.drag_offer = Some(offer);
                let payload = state.drag_hint();
                let pos = state.drag_pos;
                let _ = state
                    .with_host(|host, window| host.drag_enter(&payload, pos, window));
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if state.drag_offer.is_none() {
                    return;
                }
                state.drag_pos = state.drag_point(x as f32, y as f32);
                let payload = state.drag_hint();
                let pos = state.drag_pos;
                let _ = state
                    .with_host(|host, window| host.drag_over(&payload, pos, window));
            }
            wl_data_device::Event::Leave => {
                if let Some(offer) = state.drag_offer.take() {
                    offer.destroy();
                }
                let was_entered = std::mem::take(&mut state.drag_entered);
                state.drag_mime = None;
                state.drag_uri = false;
                state.drag_mimes.clear();
                if was_entered {
                    let _ = state.with_host(|host, window| host.drag_leave(window));
                }
            }
            wl_data_device::Event::Drop => {
                let Some(offer) = state.drag_offer.take() else {
                    return;
                };
                if let (Some(mime), Ok((reader, write))) = (state.drag_mime.take(), DropReader::new()) {
                    offer.receive(mime, write.as_fd());
                    state.pending_drop = Some(PendingDrop {
                        offer,
                        reader,
                        pos: state.drag_pos,
                        uri: state.drag_uri,
                    });
                } else {
                    offer.destroy();
                    let _ = state.with_host(|host, window| host.drag_leave(window));
                }
                state.drag_entered = false;
                state.drag_uri = false;
                state.drag_mimes.clear();
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(WindowState, wl_data_device::WlDataDevice, [
        0 => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for WindowState {
    fn event(
        state: &mut Self,
        _offer: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            state.pending_mimes.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for WindowState {
    fn event(
        state: &mut Self,
        source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let is_drag = state.drag_source.as_ref() == Some(source);
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                let data = if is_drag {
                    state.drag_payload.as_ref().map(|payload| match payload {
                        DragData::Files(_) => build_uri_list(payload),
                        DragData::Text(text) if is_text_mime(&mime_type) => text.clone(),
                        DragData::Text(_) => String::new(),
                    })
                } else if state.data_source.as_ref() == Some(source) && is_text_mime(&mime_type) {
                    Some(state.clipboard.clone())
                } else {
                    None
                };
                if let Some(data) = data {
                    // A receiver may drain its pipe slowly. Never block input
                    // or frame callbacks while it reads a large selection.
                    let _ = std::thread::Builder::new().name("wayland-transfer".into()).spawn(move || {
                        let _ = std::fs::File::from(fd).write_all(data.as_bytes());
                    });
                }
            }
            wl_data_source::Event::Cancelled => {
                if is_drag {
                    state.drag_source = None;
                    state.drag_payload = None;
                    state.drag_action = DropEffect::None;
                    let _ = state
                        .with_host(|host, window| host.drag_finished(DropEffect::None, window));
                } else if state.data_source.as_ref() == Some(source) {
                    state.data_source = None;
                    state.clipboard.clear();
                }
                if source.is_alive() {
                    source.destroy();
                }
            }
            wl_data_source::Event::Action { dnd_action } => {
                if is_drag {
                    state.drag_action = dnd_effect(dnd_action);
                }
            }
            wl_data_source::Event::DndFinished => {
                if is_drag {
                    let effect = state.drag_action;
                    source.destroy();
                    state.drag_source = None;
                    state.drag_payload = None;
                    state.drag_action = DropEffect::None;
                    let _ = state
                        .with_host(|host, window| host.drag_finished(effect, window));
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
        _event: <zxdg_decoration_manager_v1::ZxdgDecorationManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, ()> for WindowState {
    fn event(
        state: &mut Self,
        _proxy: &zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1,
        event: zxdg_toplevel_decoration_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = event {
            let server = matches!(
                mode,
                WEnum::Value(zxdg_toplevel_decoration_v1::Mode::ServerSide)
            );
            if server != state.server_decorated {
                state.server_decorated = server;
                state.dirty.push(state.full_rect());
            }
        }
    }
}

impl Dispatch<zxdg_exporter_v2::ZxdgExporterV2, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &zxdg_exporter_v2::ZxdgExporterV2,
        _event: <zxdg_exporter_v2::ZxdgExporterV2 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_exported_v2::ZxdgExportedV2, ()> for WindowState {
    fn event(
        state: &mut Self,
        _proxy: &zxdg_exported_v2::ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            state.export_handle = Some(handle);
        }
    }
}

impl Dispatch<zxdg_importer_v2::ZxdgImporterV2, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &zxdg_importer_v2::ZxdgImporterV2,
        _event: <zxdg_importer_v2::ZxdgImporterV2 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_imported_v2::ZxdgImportedV2, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &zxdg_imported_v2::ZxdgImportedV2,
        _event: zxdg_imported_v2::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // `destroyed` invalidates the relation; the window keeps running and
        // simply stops being transient.
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for WindowState {
    fn event(
        _state: &mut Self,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for WindowState {
    fn event(
        state: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            state.configured = true;
            if state.started && !state.visible {
                return;
            }
            state.visible = true;
            if !state.started {
                state.started = true;
                let _ = state.with_host(|host, window| host.started(window));
            }
            // The toplevel role is committed now; export it for dialog
            // parents (xdg-foreign v2).
            state.export_toplevel(_qh);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for WindowState {
    fn event(
        state: &mut Self,
        _toplevel: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, states } => {
                let maximized = states.chunks_exact(4).any(|bytes| {
                    u32::from_ne_bytes(bytes.try_into().unwrap()) == xdg_toplevel::State::Maximized as u32
                });
                state.visual = if maximized { WindowVisualState::Maximized } else { WindowVisualState::Normal };
                // Zero on either axis leaves just that dimension to the client.
                if width > 0 || height > 0 {
                    let (w, h) = state.logical_total();
                    let axis = |v: i32, fallback| if v > 0 { v.min(u16::MAX as i32) as u16 } else { fallback };
                    state.pending = Some((axis(width, w), axis(height, h)));
                }
            }
            xdg_toplevel::Event::Close => {
                // A modal dialog owns the session; the owner ignores the close
                // box until its result arrives (the WM may still map it).
                if state.modal_dialogs == 0 {
                    state.request_close();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_positioner::XdgPositioner, ()> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &xdg_positioner::XdgPositioner,
        _event: <xdg_positioner::XdgPositioner as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_surface::XdgSurface, PopupTag> for WindowState {
    fn event(
        state: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _data: &PopupTag,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            if let Some(index) = state
                .menu
                .iter()
                .position(|popup| popup.xdg_surface == *xdg_surface)
            {
                if let Some(popup) = state.menu.get_mut(index) {
                    popup.configured = true;
                }
                let _ = state.ensure_menu_buffer(index, qh);
                if index == 0 {
                    state.raise_menu_opened();
                }
            }
        }
    }
}

impl Dispatch<xdg_popup::XdgPopup, ()> for WindowState {
    fn event(
        state: &mut Self,
        _popup: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // The buffer is attached only after the popup's `xdg_surface` sends
        // `configure` and we ack it; attaching on this event is a protocol
        // error ("xdg_surface has never been configured").
        if let xdg_popup::Event::PopupDone = event {
            if let Some(index) = state
                .menu
                .iter()
                .position(|popup| popup.popup == *_popup)
            {
                if index == 0 {
                    state.close_menu(None);
                } else {
                    state.close_submenus(index - 1);
                }
            }
        }
    }
}

impl Dispatch<xdg_positioner::XdgPositioner, TooltipTag> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &xdg_positioner::XdgPositioner,
        _event: <xdg_positioner::XdgPositioner as Proxy>::Event,
        _data: &TooltipTag,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_region::WlRegion, TooltipTag> for WindowState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_region::WlRegion,
        _event: <wl_region::WlRegion as Proxy>::Event,
        _data: &TooltipTag,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_surface::XdgSurface, TooltipTag> for WindowState {
    fn event(
        state: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _data: &TooltipTag,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            xdg_surface.ack_configure(serial);
            state.paint_tooltip();
        }
    }
}

impl Dispatch<xdg_popup::XdgPopup, TooltipTag> for WindowState {
    fn event(
        state: &mut Self,
        _popup: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _data: &TooltipTag,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_popup::Event::PopupDone = event {
            state.hide_tooltip();
        }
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
    window_hotkeys: Vec<(Hotkey, u32)>,
    owner: Option<isize>,
    modal: bool,
    ime: bool,
    /// The owner toplevel's xdg-foreign handle (a dialog window imports it).
    wayland_parent: Option<String>,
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
            owner: None,
            modal: false,
            ime: true,
            wayland_parent: None,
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

    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    pub fn ime(mut self, ime: bool) -> Self {
        self.ime = ime;
        self
    }

    /// The owner toplevel's xdg-foreign handle: the dialog window imports it
    /// and becomes transient for the owner (`zxdg_imported_v2`).
    pub fn wayland_parent(mut self, handle: impl Into<String>) -> Self {
        self.wayland_parent = Some(handle.into());
        self
    }

    pub fn menu_bar(mut self, menu_bar: MenuBarModel) -> Self {
        self.menu_bar = Some(menu_bar);
        self
    }

    pub fn renderer(self, _renderer: Renderer) -> Self {
        self
    }

    #[cfg(feature = "custom-backend")]
    pub fn custom_backend(
        self,
        _backend: Box<dyn crate::backend::custom::CustomBackend>,
    ) -> Self {
        self
    }

    pub fn window_hotkey(mut self, hotkey: Hotkey, command: u32) -> Self {
        if command != 0 {
            self.window_hotkeys.push((hotkey, command));
        }
        self
    }

    pub fn window_hotkeys(
        mut self,
        hotkeys: impl IntoIterator<Item = (Hotkey, u32)>,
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
        run(self)
    }
}

// ---------------------------------------------------------------------------
// Event loop
// ---------------------------------------------------------------------------

fn run(builder: WindowBuilder) -> io::Result<i32> {
    let conn = Connection::connect_to_env()
        .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))?;
    let mut queue = conn.new_event_queue::<WindowState>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());

    let mut painter = crate::painter::Painter::new();
    painter.set_theme(&builder.theme, builder.dark);
    // Tray/dialog and AT-SPI threads write one byte to their self-pipe; the
    // event loop polls it next to the Wayland socket.
    let (wake_read, wake_write) = UnixStream::pair()?;
    let _ = wake_read.set_nonblocking(true);
    let _ = wake_write.set_nonblocking(true);
    let dialog_wake = wake_write.try_clone()?;
    let (a11y_wake_read, a11y_wake_write) = UnixStream::pair()?;
    let _ = a11y_wake_read.set_nonblocking(true);
    let _ = a11y_wake_write.set_nonblocking(true);
    let app_id = builder.app_id.clone();
    let ime_enabled = builder.ime;
    let a11y = A11yBus::start(
        a11y_wake_write,
        app_id.clone().unwrap_or_default(),
        builder.title.clone(),
    );
    let mut state = WindowState {
        compositor: None,
        shm: None,
        wm_base: None,
        seat: None,
        outputs: Vec::new(),
        fractional_manager: None,
        fractional: None,
        preferred_scale: None,
        viewporter: None,
        viewport: None,
        exporter: None,
        exported: None,
        export_handle: None,
        importer: None,
        imported: None,
        wayland_parent: builder.wayland_parent,
        text_input_manager_v3: None,
        text_input_manager_v1: None,
        text_input_v3: None,
        text_input_v1: None,
        text_input: TextInputState::default(),
        text_enabled: false,
        text_commits: 0,
        text_state_dirty: false,
        ime_enabled,
        ime_active: false,
        caret: None,
        caret_on: true,
        caret_next: None,
        clear_composition: false,
        decoration_manager: None,
        decoration: None,
        server_decorated: false,
        surface: None,
        xdg_surface: None,
        toplevel: None,
        keyboard: None,
        layout: None,
        repeat: keyboard::Repeat::default(),
        input: pointer::Pointer::default(),
        pointer: None,
        pointer_surface: None,
        data_manager: None,
        data_device: None,
        data_source: None,
        clipboard: String::new(),
        clipboard_offer: None,
        clipboard_mimes: Vec::new(),
        pending_mimes: Vec::new(),
        drag_offer: None,
        drag_mimes: Vec::new(),
        drag_mime: None,
        drag_uri: false,
        drag_pos: Point::new(0.0, 0.0),
        drag_entered: false,
        pending_drop: None,
        drag_source: None,
        drag_payload: None,
        drag_action: DropEffect::None,
        pointer_press_serial: None,
        system_drag: true,
        queue_handle: Some(qh.clone()),
        connection: Some(conn.clone()),
        last_serial: 0,
        menu: Vec::new(),
        pending_menu: None,
        pending_click: None,
        menu_widget: None,
        menu_source: MenuSource::Programmatic,
        menu_deadline: None,
        deferred_close: None,
        type_ahead: TypeAhead::default(),
        output_size: Size::new(1280.0, 800.0),
        buffers: [None, None],
        last_frame: None,
        frame_callback: None,
        chrome_dirty: true,
        scale: 1.0,
        dpi: 96.0,
        size: builder.size,
        total: builder.size,
        initial: builder.size,
        min_size: builder.min_size,
        pixels_w: 0,
        pixels_h: 0,
        title_px: 0,
        dirty: Vec::new(),
        configured: false,
        pending: None,
        running: true,
        exit_code: 0,
        started: false,
        loaded: false,
        active: false,
        visible: false,
        visual: WindowVisualState::Normal,
        title: builder.title.clone(),
        app_id,
        theme: builder.theme.clone(),
        dark: builder.dark,
        notifications: Notifications::default(),
        tray: StatusNotifier::new(wake_write),
        wake_read,
        dialogs: DialogQueue::new(dialog_wake),
        next_dialog_id: 1,
        modal_dialogs: 0,
        a11y,
        a11y_dirty: false,
        a11y_wake_read,
        hotkey_capture: false,
        alt_tap_pending: false,
        alt_underlines: false,
        tooltip_text: None,
        tooltip_target: Rect::from_xywh(0.0, 0.0, 0.0, 0.0),
        tooltip_anchor: TooltipAnchor::Pointer(Point::new(0.0, 0.0)),
        tooltip_due: None,
        tooltip_hide_at: None,
        tooltip_popup: None,
        painter,
        software: SoftwareResources::new(),
        host: Some(builder.host),
        menu_bar: builder.menu_bar,
        window_hotkeys: builder.window_hotkeys,
        cursor: Cursor::Arrow,
        pointer_pos: Point::new(0.0, 0.0),
        close_hover: false,
        in_content: false,
        buttons: 0,
        modifiers: 0,
        invalidations: 0,
        animation: None,
        next_timer: None,
    };

    queue
        .roundtrip(&mut state)
        .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))?;
    state.ensure_data_device(&qh);
    create_window(&mut state, &qh, &builder.app_id)?;
    state.import_parent(&qh);
    state.ensure_text_input(&qh);

    while state.running {
        if state.configured {
            let logical = state.logical_total();
            state.ensure_buffer(logical, &qh)?;
        }
        let now = Instant::now();
        if state.caret_next.is_some_and(|deadline| now >= deadline) {
            state.caret_on = !state.caret_on;
            state.caret_next = state.caret.map(|_| now + Duration::from_millis(530));
            if let Some(rect) = state.caret {
                crate::platform::linux_common::invalidate(&mut state.dirty, rect, state.size);
            }
        }
        state.poll_drop(now);
        state.tick_touch(now);
        state.apply_cursor();
        if let Some(key) = state.repeat.tick(Instant::now()) {
            handle_key(&mut state, key, WEnum::Value(wl_keyboard::KeyState::Pressed), true, &qh);
        }
        if let Some(period) = state.animation {
            let now = Instant::now();
            if state.next_timer.is_none_or(|at| now >= at) {
                state.next_timer = Some(now + period);
                let _ = state.with_host(|host, window| host.timer(window));
            }
        }
        if state
            .menu_deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            state.menu_deadline = None;
            state.close_menu(None);
        }
        if state.tooltip_due.is_some_and(|at| Instant::now() >= at) {
            state.tooltip_due = None;
            state.show_tooltip(&qh);
        }
        if state
            .tooltip_hide_at
            .is_some_and(|at| Instant::now() >= at)
        {
            state.hide_tooltip();
        }
        if let Some((widget, mut command)) = state.pending_click.take() {
            let source = if state.menu_widget == Some(widget) {
                state.menu_source
            } else {
                MenuSource::Programmatic
            };
            let _ = state.with_host(|host, window| {
                let decision = host.menu_event(&mut MenuEvent::Selected {
                    widget: Some(widget), source, command: &mut command,
                }, window);
                if decision != MenuDecision::Handled {
                    host.menu_command(widget, command, window);
                }
            });
        }
        state.open_pending_menu(&qh)?;
        if state.configured {
            state.paint()?;
        }
        state.flush_text_input();
        conn.flush()
            .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))?;

        if !state.running {
            break;
        }
        if state.pending_click.is_some() || state.pending_menu.is_some() {
            continue;
        }
        let timeout = [
            state.next_timer, state.tooltip_due, state.tooltip_hide_at, state.caret_next,
            state.menu_deadline, state.repeat.deadline(), state.input.long_press,
            state.pending_drop.as_ref().map(|drop| drop.reader.deadline),
        ]
            .into_iter()
            .flatten()
            .min()
            .map(|at| crate::platform::linux_common::poll_timeout(at.saturating_duration_since(Instant::now())))
            .unwrap_or(-1);
        let guard = match queue.prepare_read() {
            Some(guard) => guard,
            None => {
                queue
                    .dispatch_pending(&mut state)
                    .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))?;
                state.flush_text_input();
                state.dispatch_dbus_events();
                continue;
            }
        };
        let mut fds = [
            libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: state.wake_read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: state.pending_drop.as_ref().map_or(-1, |drop| drop.reader.pipe.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: state.a11y_wake_read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "Wayland compositor disconnected"));
        }
        if fds[0].revents & libc::POLLIN != 0 {
            if let Err(error) = guard.read() {
                match error {
                    wayland_client::backend::WaylandError::Io(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    error => return Err(io::Error::other(error)),
                }
            }
        } else {
            drop(guard);
        }
        queue
            .dispatch_pending(&mut state)
            .map_err(|error| io::Error::new(io::ErrorKind::Other, error.to_string()))?;
        state.flush_text_input();
        if ready > 0 {
            state.dispatch_dbus_events();
        } else {
            state.refresh_a11y();
        }
    }
    let _ = state.with_host(|host, window| host.destroying(window));
    // The dialog-parent objects are only meaningful while the window lives;
    // revoking them keeps the compositor's bookkeeping tidy.
    if let Some(imported) = state.imported.take() {
        imported.destroy();
    }
    if let Some(exported) = state.exported.take() {
        exported.destroy();
    }
    if let Some(exporter) = state.exporter.take() {
        exporter.destroy();
    }
    if let Some(importer) = state.importer.take() {
        importer.destroy();
    }
    let _ = conn.flush();
    Ok(state.exit_code)
}

fn create_window(
    state: &mut WindowState,
    qh: &QueueHandle<WindowState>,
    app_id: &Option<String>,
) -> io::Result<()> {
    let compositor = state
        .compositor
        .as_ref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "compositor unavailable"))?;
    let wm_base = state
        .wm_base
        .as_ref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "xdg_wm_base unavailable"))?;

    let surface = compositor.create_surface(qh, ());
    // Stage 5: a viewport maps the scaled buffer onto the logical surface
    // size; `wp_fractional_scale_v1` reports the preferred scale.
    let viewport = state
        .viewporter
        .as_ref()
        .map(|viewporter| viewporter.get_viewport(&surface, qh, ()));
    let fractional = state
        .fractional_manager
        .as_ref()
        .filter(|_| viewport.is_some())
        .map(|manager| manager.get_fractional_scale(&surface, qh, ()));
    let xdg_surface = wm_base.get_xdg_surface(&surface, qh, ());
    let toplevel = xdg_surface.get_toplevel(qh, ());
    if let Some(manager) = state.decoration_manager.as_ref() {
        let decoration = manager.get_toplevel_decoration(&toplevel, qh, ());
        decoration.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
        state.decoration = Some(decoration);
    }
    toplevel.set_title(state.title.clone());
    toplevel.set_app_id(
        app_id
            .clone()
            .unwrap_or_else(|| "bamboo-native-ui".to_string()),
    );
    let min = state.min_size;
    toplevel.set_min_size(
        min.width.round() as i32,
        (min.height + TITLE_H).round() as i32,
    );
    surface.commit();

    state.surface = Some(surface);
    state.xdg_surface = Some(xdg_surface);
    state.toplevel = Some(toplevel);
    state.viewport = viewport;
    state.fractional = fractional;
    state.update_output();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_keycodes_are_evdev_codes() {
        for (evdev, key) in [
            (1, KeyCode::Escape),
            (14, KeyCode::Backspace),
            (15, KeyCode::Tab),
            (28, KeyCode::Enter),
            (57, KeyCode::Space),
            (102, KeyCode::Home),
            (103, KeyCode::Up),
            (104, KeyCode::PageUp),
            (105, KeyCode::Left),
            (106, KeyCode::Right),
            (107, KeyCode::End),
            (108, KeyCode::Down),
            (109, KeyCode::PageDown),
            (110, KeyCode::Insert),
            (111, KeyCode::Delete),
        ] {
            assert_eq!(
                wire_key(evdev, false).map(|(code, _)| code),
                Some(key),
                "evdev {evdev}"
            );
        }
    }

    #[test]
    fn us_letters_round_trip() {
        // evdev keycode and the letter index (`a` = 0) it produces.
        const LETTERS: [(u32, u8); 26] = [
            (30, 0),  // a
            (48, 1),  // b
            (46, 2),  // c
            (32, 3),  // d
            (18, 4),  // e
            (33, 5),  // f
            (34, 6),  // g
            (35, 7),  // h
            (23, 8),  // i
            (36, 9),  // j
            (37, 10), // k
            (38, 11), // l
            (50, 12), // m
            (49, 13), // n
            (24, 14), // o
            (25, 15), // p
            (16, 16), // q
            (19, 17), // r
            (31, 18), // s
            (20, 19), // t
            (22, 20), // u
            (47, 21), // v
            (17, 22), // w
            (45, 23), // x
            (21, 24), // y
            (44, 25), // z
        ];
        for (evdev, index) in LETTERS {
            let lower = (b'a' + index) as char;
            assert_eq!(
                wire_key(evdev, false),
                Some((KeyCode::Letter(index), Some(lower))),
                "evdev {evdev}"
            );
            assert_eq!(
                wire_key(evdev, true),
                Some((KeyCode::Letter(index), Some(lower.to_ascii_uppercase()))),
                "evdev {evdev} with shift"
            );
        }
    }

    #[test]
    fn digits_punctuation_and_space_type_their_characters() {
        assert_eq!(wire_key(2, false), Some((KeyCode::Digit(1), Some('1'))));
        assert_eq!(wire_key(2, true), Some((KeyCode::Digit(1), Some('!'))));
        assert_eq!(wire_key(11, false), Some((KeyCode::Digit(0), Some('0'))));
        assert_eq!(wire_key(11, true), Some((KeyCode::Digit(0), Some(')'))));
        assert_eq!(wire_key(57, false), Some((KeyCode::Space, Some(' '))));
        assert_eq!(wire_key(12, false), Some((KeyCode::Other(0xBD), Some('-'))));
        assert_eq!(wire_key(12, true), Some((KeyCode::Other(0xBD), Some('_'))));
        assert_eq!(wire_key(53, false), Some((KeyCode::Other(0xBF), Some('/'))));
        assert_eq!(wire_key(53, true), Some((KeyCode::Other(0xBF), Some('?'))));
    }

    #[test]
    fn unmapped_keys_are_ignored() {
        // Modifier keys are tracked by the `modifiers` event, not dispatched.
        assert_eq!(wire_key(42, false), None);
        assert_eq!(wire_key(0, false), None);
    }

    #[test]
    fn drop_waits_for_eof_even_across_split_utf8_characters() {
        let (mut reader, write) = DropReader::new().unwrap();
        let mut writer = std::fs::File::from(write);
        let now = Instant::now();
        let bytes = "竹".as_bytes();
        assert!(!reader.poll(now).unwrap());
        writer.write_all(&bytes[..1]).unwrap();
        assert!(!reader.poll(now).unwrap());
        assert!(!reader.poll(now).unwrap());
        writer.write_all(&bytes[1..]).unwrap();
        drop(writer);
        assert!(!reader.poll(now).unwrap());
        assert!(reader.poll(now).unwrap());
        assert_eq!(reader.bytes, bytes);
    }

    #[test]
    fn stalled_and_empty_transfers_are_not_drops() {
        let (mut reader, write) = DropReader::new().unwrap();
        let mut writer = std::fs::File::from(write);
        writer.write_all(b"prefix").unwrap();
        assert!(!reader.poll(Instant::now()).unwrap());
        assert!(reader.poll(reader.deadline).is_err());
        let (mut reader, write) = DropReader::new().unwrap();
        drop(write);
        assert!(reader.poll(Instant::now()).is_err());
    }

    #[test]
    fn plain_text_drops_preserve_spacing_and_literal_urls() {
        let text = "  # header\n\nfile:///tmp/example\n  ";
        assert_eq!(parse_drop_text(text, false), DragData::text(text));
    }

    #[test]
    fn drag_mime_prefers_files_then_text() {
        let mimes = |list: &[&str]| {
            list.iter()
                .map(|mime| (*mime).to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            drag_mime_for(&mimes(&["text/plain", "text/uri-list"])),
            Some((true, "text/uri-list"))
        );
        assert_eq!(
            drag_mime_for(&mimes(&["text/plain", "text/plain;charset=utf-8"])),
            Some((false, "text/plain;charset=utf-8"))
        );
        assert_eq!(drag_mime_for(&mimes(&["image/png"])), None);
    }

    #[test]
    fn uri_list_round_trips() {
        let data = DragData::files(["/tmp/a b.png", "/tmp/café.txt"]);
        let list = build_uri_list(&data);
        assert_eq!(
            list,
            "file:///tmp/a%20b.png\r\nfile:///tmp/caf%C3%A9.txt\r\n"
        );
        assert_eq!(
            parse_drop_text(&list, true),
            DragData::Files(vec![
                std::path::PathBuf::from("/tmp/a b.png"),
                std::path::PathBuf::from("/tmp/café.txt"),
            ])
        );
    }

    #[test]
    fn text_drops_keep_non_file_uris_as_text() {
        let text = "# comment\r\nfile:///tmp/one.txt\r\nhttps://example.com/x\r\n";
        assert_eq!(
            parse_drop_text(text, true),
            DragData::Files(vec![std::path::PathBuf::from("/tmp/one.txt")])
        );
        assert_eq!(
            parse_drop_text("hello\r\n", false),
            DragData::Text("hello".to_string())
        );
        assert_eq!(
            parse_drop_text("https://example.com/x\r\n", false),
            DragData::Text("https://example.com/x".to_string())
        );
    }

    #[test]
    fn fractional_scale_uses_120ths() {
        assert_eq!(fractional_scale(120), 1.0);
        assert_eq!(fractional_scale(180), 1.5);
        assert_eq!(fractional_scale(144), 1.2);
        assert_eq!(fractional_scale(240), 2.0);
    }

    #[test]
    fn dnd_actions_map_to_drop_effects() {
        assert_eq!(
            dnd_effect(WEnum::Value(wl_data_device_manager::DndAction::Copy)),
            DropEffect::Copy
        );
        assert_eq!(
            dnd_effect(WEnum::Value(wl_data_device_manager::DndAction::Move)),
            DropEffect::Move
        );
        assert_eq!(
            dnd_effect(WEnum::Value(wl_data_device_manager::DndAction::None)),
            DropEffect::None
        );
    }
}
