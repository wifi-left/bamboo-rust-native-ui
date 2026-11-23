// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Win32 window host: class registration, message loop, DPI, timers and the
//! `WM_PAINT` double-buffer pipeline.
//!
//! The host owns one persistent back buffer and merges the dirty rectangles
//! handed to it by the application. Only their bounding box is blitted, so a
//! hover change that invalidates two small rectangles costs two small blits.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient, UpdateWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWL_EXSTYLE, GWLP_USERDATA, GW_HWNDPREV, GetClientRect, GetMessageW, GetWindow,
    GetClassNameW, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HWND_TOP, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZENS,
    IDC_SIZEWE, IsIconic, IsWindowVisible, KillTimer, LoadCursorW, MINMAXINFO, MSG,
    PostQuitMessage, RegisterClassW, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCCREATE, WM_NCDESTROY,
    WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SETCURSOR, WM_SHOWWINDOW, WM_SIZE,
    WM_SYSKEYDOWN, WM_TIMER, WM_WINDOWPOSCHANGED, WNDCLASSW, WNDCLASS_STYLES, WINDOW_EX_STYLE,
    WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, Result, w};

use crate::backend::gdi::{GdiCanvas, GdiDoubleBuffer, GdiResources};
use crate::event::{Event, KeyCode, KeyEvent, MouseButton};
use crate::geometry::{Point, PxRect, Rect, Size};
use crate::host::{Host, PaintCtx};
use crate::painter::Painter;

/// `WM_MOUSELEAVE` is declared in the controls module; keep the numeric value
/// local so this crate does not need that feature.
const WM_MOUSELEAVE: u32 = 0x02A3;
const ANIMATION_TIMER: usize = 1;
const OCCLUSION_TIMER: usize = 2;
const HTCLIENT_CODE: u32 = 1;

/// Mouse cursor shapes a host may request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    IBeam,
    SizeWE,
    SizeNS,
}

fn class_name() -> PCWSTR {
    w!("BambooNativeUiWindow")
}

static DPI_AWARE: OnceLock<()> = OnceLock::new();
static CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

struct WindowState {
    host: Option<Box<dyn Host>>,
    painter: Painter,
    gdi: GdiResources,
    buffer: GdiDoubleBuffer,
    dirty: Vec<Rect>,
    hwnd: HWND,
    size: Size,
    min_size: Size,
    dpi: f32,
    /// Exposed client pieces; empty while fully covered or minimized.
    visible: Vec<Rect>,
    exposed: bool,
    cursor: Cursor,
    capturing: bool,
    /// Number of rectangle invalidations (diagnostics / bench).
    invalidations: u64,
    timer_ms: u32,
    tracking_leave: bool,
    /// Set by `flush`; the host paints synchronously after its callback.
    flush_requested: bool,
    quit_code: i32,
}

impl WindowState {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    fn invalidate(&mut self, rect: Rect) {
        self.invalidate_impl(rect, false);
    }

    /// Invalidate even while covered. Used when a covering child window hides
    /// (the pixels must be repainted) and by the benchmark harness.
    fn invalidate_force(&mut self, rect: Rect) {
        self.invalidate_impl(rect, true);
    }

    fn invalidate_impl(&mut self, rect: Rect, force: bool) {
        if !force && !self.exposed {
            return;
        }
        let Some(rect) = rect.intersect(Rect::from_size(self.size)) else {
            return;
        };
        let pieces = if force || self.visible.is_empty() {
            vec![rect]
        } else {
            let mut pieces = Vec::new();
            for visible in &self.visible {
                if let Some(piece) = rect.intersect(*visible) {
                    pieces.push(piece);
                }
            }
            pieces
        };
        for piece in pieces {
            if piece.is_empty() {
                continue;
            }
            self.invalidations += 1;
            self.dirty.push(piece);
            let px = piece.to_px(self.scale());
            let device = RECT {
                left: px.left - 1,
                top: px.top - 1,
                right: px.right + 1,
                bottom: px.bottom + 1,
            };
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), Some(&device), false);
            }
        }
    }

    fn invalidate_all(&mut self) {
        self.invalidate(Rect::from_size(self.size));
    }

    /// Re-scan z-order and repaint once when the window becomes exposed again.
    fn refresh_visibility(&mut self) {
        let was = self.exposed;
        self.scan_visibility();
        if self.exposed && !was {
            self.dirty.clear();
            self.invalidate_all();
        }
    }

    /// Exposed = client pieces not covered by opaque windows above us.
    ///
    /// Layered and click-through windows are never treated as opaque: their
    /// pixels may be partly transparent, so skipping what is below them would
    /// leave stale content.
    fn scan_visibility(&mut self) {
        let full = Rect::from_size(self.size);
        let visible = unsafe { IsWindowVisible(self.hwnd).as_bool() };
        let iconic = unsafe { IsIconic(self.hwnd).as_bool() };
        if !visible || iconic || full.is_empty() {
            if std::env::var_os("BAMBOO_UI_DEBUG").is_some() {
                eprintln!(
                    "bamboo-ui: scan cleared (visible={visible} iconic={iconic} size={:?})",
                    full.size()
                );
            }
            self.visible.clear();
            self.exposed = false;
            return;
        }
        let mut pieces = vec![full];
        let mut above = unsafe { GetWindow(self.hwnd, GW_HWNDPREV) }.ok();
        let mut guard = 0;
        while let Some(window) = above {
            guard += 1;
            if guard > 128 {
                break;
            }
            if let Some(cover) = occluder_rect(self.hwnd, window, self.scale(), full) {
                let mut next = Vec::new();
                for piece in &pieces {
                    next.extend(subtract(*piece, cover));
                }
                pieces = next;
                if pieces.is_empty() {
                    if std::env::var_os("BAMBOO_UI_DEBUG").is_some() {
                        let mut class = [0u16; 128];
                        let class_len = unsafe { GetClassNameW(window, &mut class) }.max(0) as usize;
                        let mut title = [0u16; 256];
                        let title_len = unsafe { GetWindowTextW(window, &mut title) }.max(0) as usize;
                        eprintln!(
                            "bamboo-ui: client covered by {window:?} rect={cover:?} class={} title={}",
                            String::from_utf16_lossy(&class[..class_len]),
                            String::from_utf16_lossy(&title[..title_len])
                        );
                    }
                    break;
                }
                // Over-drawing is safe, under-drawing is not: if the exposure
                // set fragments too much, repaint the whole client instead.
                if pieces.len() > 64 {
                    pieces = vec![full];
                    break;
                }
            }
            above = unsafe { GetWindow(window, GW_HWNDPREV) }.ok();
        }
        self.visible = pieces;
        self.exposed = !self.visible.is_empty();
    }

    fn set_timer(&mut self, interval: Option<Duration>) {
        let millis = interval
            .map(|value| value.as_millis().clamp(1, u32::MAX as u128) as u32)
            .unwrap_or(0);
        if millis == self.timer_ms {
            return;
        }
        unsafe {
            if millis > 0 {
                SetTimer(Some(self.hwnd), ANIMATION_TIMER, millis, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), ANIMATION_TIMER);
            }
        }
        self.timer_ms = millis;
    }

    fn paint(&mut self, hdc: windows::Win32::Graphics::Gdi::HDC, rc: RECT) {
        let scale = self.scale();
        let full = Rect::from_size(self.size);
        let mut dirty = std::mem::take(&mut self.dirty);
        for rect in &mut dirty {
            *rect = rect.intersect(full).unwrap_or_default();
        }
        dirty.retain(|rect| !rect.is_empty());
        if dirty.is_empty() {
            if rc.right > rc.left && rc.bottom > rc.top {
                dirty.push(Rect::new(
                    rc.left as f32 / scale,
                    rc.top as f32 / scale,
                    rc.right as f32 / scale,
                    rc.bottom as f32 / scale,
                ));
            } else {
                dirty.push(full);
            }
        }
        // Many small invalidations cost more blits than one full repaint.
        let covered: f32 = dirty
            .iter()
            .map(|rect| rect.width() * rect.height())
            .sum();
        let total = (full.width() * full.height()).max(1.0);
        if dirty.len() > 16 || covered > total * 0.55 {
            dirty.clear();
            dirty.push(full);
        }

        let mut bounds = PxRect::default();
        for rect in &dirty {
            bounds = bounds.union(rect.to_px(scale));
        }
        let client = full.to_px(scale);
        let Some(bounds) = bounds.intersect(client) else {
            return;
        };

        self.buffer
            .ensure(hdc, client.width().max(1), client.height().max(1));
        let Some(back) = self.buffer.dc() else {
            return;
        };

        {
            let painter = &self.painter;
            let mut canvas = GdiCanvas::new(back, &mut self.gdi, scale, self.dpi);
            let mut ctx = PaintCtx {
                painter,
                canvas: &mut canvas,
                dirty: &dirty,
                size: self.size,
                dpi: self.dpi,
            };
            let Some(mut host) = self.host.take() else {
                return;
            };
            host.paint(&mut ctx);
            self.host = Some(host);
        }
        self.buffer.blit(hdc, bounds);
    }

    fn dispatch(&mut self, event: Event) -> bool {
        let Some(mut host) = self.host.take() else {
            return false;
        };
        let hwnd = self.hwnd;
        let handled = {
            let mut window = WindowHandle {
                state: &mut *self,
                hwnd,
            };
            host.event(&event, &mut window)
        };
        self.host = Some(host);
        handled
    }

    fn dispatch_timer(&mut self) {
        let hwnd = self.hwnd;
        let Some(mut host) = self.host.take() else {
            return;
        };
        {
            let mut window = WindowHandle {
                state: &mut *self,
                hwnd,
            };
            host.timer(&mut window);
        }
        self.host = Some(host);
        if std::mem::take(&mut self.flush_requested) {
            unsafe {
                let _ = UpdateWindow(hwnd);
            }
        }
    }

    fn dispatch_resize(&mut self) {
        let size = self.size;
        let dpi = self.dpi;
        let Some(mut host) = self.host.take() else {
            return;
        };
        let hwnd = self.hwnd;
        {
            let mut window = WindowHandle {
                state: &mut *self,
                hwnd,
            };
            host.resize(size, dpi, &mut window);
        }
        self.host = Some(host);
    }

    fn dispatch_dpi(&mut self) {
        let dpi = self.dpi;
        let Some(mut host) = self.host.take() else {
            return;
        };
        let hwnd = self.hwnd;
        {
            let mut window = WindowHandle {
                state: &mut *self,
                hwnd,
            };
            host.dpi_changed(dpi, &mut window);
        }
        self.host = Some(host);
    }
}

/// Builds and runs one native window.
pub struct WindowBuilder {
    title: String,
    size: Size,
    min_size: Size,
    theme: crate::theme::ThemeSettings,
    dark: bool,
    host: Box<dyn Host>,
}

impl WindowBuilder {
    pub fn new(host: impl Host + 'static) -> Self {
        Self {
            title: "Bamboo Native UI".to_string(),
            size: Size::new(900.0, 620.0),
            min_size: Size::new(320.0, 240.0),
            theme: crate::theme::ThemeSettings::default(),
            dark: true,
            host: Box::new(host),
        }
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

    pub fn theme(mut self, settings: crate::theme::ThemeSettings, dark: bool) -> Self {
        self.theme = settings;
        self.dark = dark;
        self
    }

    /// Create the window, run the message loop, and return the exit code.
    pub fn run(self) -> Result<i32> {
        ensure_process_dpi_awareness();
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None)?.0 });
        register_class(instance)?;

        let system_dpi = unsafe { GetDpiForSystem() };
        let system_scale = if system_dpi > 0 {
            system_dpi as f32 / 96.0
        } else {
            1.0
        };

        let mut painter = Painter::new();
        painter.set_theme(&self.theme, self.dark);
        let state = Box::new(WindowState {
            host: Some(self.host),
            painter,
            gdi: GdiResources::new(),
            buffer: GdiDoubleBuffer::new(),
            dirty: Vec::new(),
            hwnd: HWND::default(),
            size: self.size,
            min_size: self.min_size,
            dpi: system_dpi.max(96) as f32,
            visible: vec![Rect::from_size(self.size)],
            exposed: true,
            cursor: Cursor::Arrow,
            capturing: false,
            invalidations: 0,
            timer_ms: 0,
            tracking_leave: false,
            flush_requested: false,
            quit_code: 0,
        });
        let ptr = Box::into_raw(state);
        let title = wide(&self.title);
        let hwnd = match unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class_name(),
                PCWSTR(title.as_ptr()),                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                (self.size.width * system_scale).round().max(1.0) as i32,
                (self.size.height * system_scale).round().max(1.0) as i32,
                None,
                None,
                Some(instance),
                Some(ptr as *const c_void),
            )
        } {
            Ok(hwnd) => hwnd,
            Err(error) => {
                drop(unsafe { Box::from_raw(ptr) });
                return Err(error);
            }
        };

        unsafe {
            (*ptr).hwnd = hwnd;
            let dpi = normalize_dpi(GetDpiForWindow(hwnd));
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            (*ptr).dpi = dpi;
            (*ptr).size = client_size(client, dpi);
            (*ptr).visible = vec![Rect::from_size((*ptr).size)];
            (*ptr).exposed = true;
            let _ = ShowWindow(hwnd, SW_SHOW);
            SetTimer(Some(hwnd), OCCLUSION_TIMER, 500, None);
            (*ptr).scan_visibility();
        }

        // `started` runs after the window is visible so hosts can install the
        // animation timer without racing the first WM_SIZE.
        {
            let state = unsafe { &mut *ptr };
            state.invalidate_all();
            let Some(mut host) = state.host.take() else {
                unreachable!("host present");
            };
            {
                let mut window = WindowHandle {
                    state: &mut *state,
                    hwnd,
                };
                host.started(&mut window);
            }
            state.host = Some(host);
        }

        let mut message = MSG::default();
        loop {
            let status = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if status.0 == -1 || !status.as_bool() {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        let code = message.wParam.0 as i32;

        // DestroyWindow frees the state in WM_NCDESTROY; if the window is
        // already gone, reclaim explicitly so nothing leaks.
        unsafe {
            let _ = DestroyWindow(hwnd);
            reclaim(hwnd);
        }
        Ok(code)
    }
}

/// Operations available from inside `Host` callbacks.
pub struct WindowHandle<'a> {
    state: &'a mut WindowState,
    hwnd: HWND,
}

impl WindowHandle<'_> {
    /// Invalidate one widget rectangle (DIPs).
    pub fn invalidate(&mut self, rect: Rect) {
        self.state.invalidate(rect);
    }

    /// Invalidate the whole client area once (page switch, resize, theme).
    pub fn invalidate_all(&mut self) {
        self.state.invalidate_all();
    }

    /// Invalidate a rectangle even while the window is covered or minimized.
    /// Use when something that covered this area just disappeared.
    pub fn invalidate_force(&mut self, rect: Rect) {
        self.state.invalidate_force(rect);
    }

    /// Invalidate the whole client even while covered.
    pub fn invalidate_all_force(&mut self) {
        let full = Rect::from_size(self.state.size);
        self.state.invalidate_force(full);
    }

    pub fn size(&self) -> Size {
        self.state.size
    }

    pub fn dpi(&self) -> f32 {
        self.state.dpi
    }

    pub fn scale(&self) -> f32 {
        self.state.scale()
    }

    /// Install or stop the animation timer. `None` means no periodic paints.
    pub fn set_animation_timer(&mut self, interval: Option<Duration>) {
        self.state.set_timer(interval);
    }

    /// Request a cursor shape for the client area.
    pub fn set_cursor(&mut self, cursor: Cursor) {
        if self.state.cursor == cursor {
            return;
        }
        self.state.cursor = cursor;
        unsafe {
            SetCursor(Some(cursor_handle(cursor)));
        }
    }

    /// Cumulative rectangle invalidations (diagnostics and benchmarks).
    pub fn invalidations(&self) -> u64 {
        self.state.invalidations
    }

    /// Paint pending invalidations immediately (synchronous `WM_PAINT`).
    /// Requested from a callback, it runs after the callback returns so the
    /// host is not re-entered.
    pub fn flush(&mut self) {
        self.state.flush_requested = true;
    }

    /// Bring the window to the top of the non-topmost z-order without
    /// activating it, then re-scan exposure. Useful right after startup when
    /// the launching console may still be above the new window.
    pub fn raise(&mut self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        self.state.refresh_visibility();
        if self.state.exposed {
            self.state.invalidate_all();
        }
    }

    /// Whether any client pixels are currently exposed.
    pub fn exposed(&self) -> bool {
        self.state.exposed
    }

    /// Number of exposed client pieces (1 = unobstructed, 0 = covered).
    pub fn visible_pieces(&self) -> usize {
        self.state.visible.len()
    }

    pub fn set_title(&mut self, title: &str) {
        let title = wide(title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(title.as_ptr()));
        }
    }

    /// Install a new theme. Drops cached fonts when the text styles change and
    /// repaints the whole window once.
    pub fn set_theme(&mut self, settings: crate::theme::ThemeSettings, dark: bool) {
        if self.state.painter.set_theme(&settings, dark) {
            self.state.gdi.clear_fonts();
        }
        self.state.invalidate_all();
    }

    /// Exit the message loop with `code`; the window is destroyed afterwards.
    pub fn quit(&mut self, code: i32) {
        self.state.quit_code = code;
        unsafe { PostQuitMessage(code) };
    }
}

fn ensure_process_dpi_awareness() {
    DPI_AWARE.get_or_init(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

fn register_class(instance: HINSTANCE) -> Result<()> {
    if CLASS_REGISTERED.get().copied().unwrap_or(false) {
        return Ok(());
    }
    let class = WNDCLASSW {
        // No CS_DBLCLKS: every press is a normal click.
        style: WNDCLASS_STYLES(0),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: class_name(),
        lpfnWndProc: Some(window_proc),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    let _ = CLASS_REGISTERED.set(true);
    Ok(())
}

unsafe fn reclaim(hwnd: HWND) {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
    if !ptr.is_null() {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
            state.paint(hdc, paint.rcPaint);
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let mut client = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut client) };
            let dpi = normalize_dpi(unsafe { GetDpiForWindow(hwnd) });
            state.dpi = dpi;
            state.size = client_size(client, dpi);
            state.refresh_visibility();
            state.invalidate_all();
            state.dispatch_resize();
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(suggested) = unsafe { (lparam.0 as *const RECT).as_ref() } {
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
            state.dpi = normalize_dpi(unsafe { GetDpiForWindow(hwnd) });
            state.gdi.clear_fonts();
            state.invalidate_all();
            state.dispatch_dpi();
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let scale = state.scale();
            info.ptMinTrackSize = POINT {
                x: (state.min_size.width * scale).round() as i32,
                y: (state.min_size.height * scale).round() as i32,
            };
            LRESULT(0)
        }
        WM_SHOWWINDOW => {
            if wparam.0 != 0 {
                state.refresh_visibility();
                state.invalidate_all();
            } else {
                state.visible.clear();
                state.exposed = false;
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGED | WM_MOVE => {
            state.refresh_visibility();
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 as u32 & 0xFFFF) == HTCLIENT_CODE {
                unsafe {
                    SetCursor(Some(cursor_handle(state.cursor)));
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_CAPTURECHANGED => {
            state.capturing = false;
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == OCCLUSION_TIMER {
                state.refresh_visibility();
            } else {
                state.dispatch_timer();
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            state.dispatch(Event::Focus(true));
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            state.dispatch(Event::Focus(false));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !state.tracking_leave {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut track);
                }
                state.tracking_leave = true;
            }
            state.dispatch(Event::PointerMove {
                pos: point_from_lparam(lparam, state.scale()),
                buttons: buttons_from_wparam(wparam.0 as u32),
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_leave = false;
            state.dispatch(Event::PointerLeave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            if !state.capturing {
                unsafe {
                    SetCapture(hwnd);
                }
                state.capturing = true;
            }
            state.dispatch(Event::PointerDown {
                pos: point_from_lparam(lparam, state.scale()),
                button: button_from_message(message),
            });
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            state.dispatch(Event::PointerUp {
                pos: point_from_lparam(lparam, state.scale()),
                button: button_from_message(message),
            });
            if state.capturing {
                unsafe {
                    let _ = ReleaseCapture();
                }
                state.capturing = false;
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let mut point = POINT {
                x: lparam.0 as i16 as i32,
                y: (lparam.0 >> 16) as i16 as i32,
            };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            let scale = state.scale();
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            state.dispatch(Event::Wheel {
                pos: Point::new(point.x as f32 / scale, point.y as f32 / scale),
                delta_x: 0.0,
                delta_y: delta,
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            state.dispatch(Event::Key(KeyEvent {
                code: KeyCode::from_vk(vk),
                vk,
                ctrl: key_down(VK_CONTROL.0 as i32),
                shift: key_down(VK_SHIFT.0 as i32),
                alt: key_down(VK_MENU.0 as i32),
                repeat: (lparam.0 & (1 << 30)) != 0,
            }));
            LRESULT(0)
        }
        WM_CHAR => {
            let value = wparam.0 as u32;
            let printable = value >= 0x20 || matches!(value, 0x08 | 0x09 | 0x0D);
            if printable && let Some(ch) = char::from_u32(value) {
                state.dispatch(Event::Char(ch));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let close = {
                let Some(mut host) = state.host.take() else {
                    return LRESULT(0);
                };
                let result = host.close();
                state.host = Some(host);
                result
            };
            if close {
                // DefWindowProc performs the default close (DestroyWindow).
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(state.quit_code) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if !ptr.is_null() {
                    let mut state = Box::from_raw(ptr);
                    if let Some(host) = state.host.as_mut() {
                        host.destroy();
                    }
                    drop(state);
                }
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn normalize_dpi(dpi: u32) -> f32 {
    if dpi > 0 { dpi as f32 } else { 96.0 }
}

fn client_size(client: RECT, dpi: f32) -> Size {
    let scale = dpi / 96.0;
    Size::new(
        (client.right - client.left).max(0) as f32 / scale,
        (client.bottom - client.top).max(0) as f32 / scale,
    )
}

fn point_from_lparam(lparam: LPARAM, scale: f32) -> Point {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
    Point::new(x / scale, y / scale)
}

fn buttons_from_wparam(wparam: u32) -> u32 {
    let left = (wparam & 0x0001 != 0) as u32;
    let right = ((wparam & 0x0002 != 0) as u32) << 1;
    let middle = ((wparam & 0x0010 != 0) as u32) << 2;
    left | right | middle
}

fn button_from_message(message: u32) -> MouseButton {
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONUP => MouseButton::Left,
        WM_RBUTTONDOWN | WM_RBUTTONUP => MouseButton::Right,
        _ => MouseButton::Middle,
    }
}

fn key_down(vk: i32) -> bool {
    (unsafe { GetKeyState(vk) } as u16 & 0x8000) != 0
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn cursor_handle(cursor: Cursor) -> windows::Win32::UI::WindowsAndMessaging::HCURSOR {
    let id = match cursor {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Hand => IDC_HAND,
        Cursor::IBeam => IDC_IBEAM,
        Cursor::SizeWE => IDC_SIZEWE,
        Cursor::SizeNS => IDC_SIZENS,
    };
    unsafe { LoadCursorW(None, id).unwrap_or_default() }
}

/// Client-space rectangle covered by `window`, if it is an opaque occluder.
fn occluder_rect(target: HWND, window: HWND, scale: f32, client: Rect) -> Option<Rect> {
    if window == target {
        return None;
    }
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return None;
        }
        let ex = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_LAYERED.0 as u32) != 0 || ex & (WS_EX_TRANSPARENT.0 as u32) != 0 {
            return None;
        }
        let mut rect = RECT::default();
        if GetWindowRect(window, &mut rect).is_err() {
            return None;
        }
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        let mut top_left = POINT {
            x: rect.left,
            y: rect.top,
        };
        let mut bottom_right = POINT {
            x: rect.right,
            y: rect.bottom,
        };
        let _ = ScreenToClient(target, &mut top_left);
        let _ = ScreenToClient(target, &mut bottom_right);
        let area = Rect::new(
            top_left.x as f32 / scale,
            top_left.y as f32 / scale,
            bottom_right.x as f32 / scale,
            bottom_right.y as f32 / scale,
        );
        area.intersect(client)
    }
}

/// `area` minus `cover`, split into at most four rectangles.
fn subtract(area: Rect, cover: Rect) -> Vec<Rect> {
    let Some(inter) = area.intersect(cover) else {
        return vec![area];
    };
    let mut out = Vec::with_capacity(4);
    if inter.top > area.top {
        out.push(Rect::new(area.left, area.top, area.right, inter.top));
    }
    if inter.bottom < area.bottom {
        out.push(Rect::new(
            area.left,
            inter.bottom,
            area.right,
            area.bottom,
        ));
    }
    if inter.left > area.left {
        out.push(Rect::new(area.left, inter.top, inter.left, inter.bottom));
    }
    if inter.right < area.right {
        out.push(Rect::new(
            inter.right,
            inter.top,
            area.right,
            inter.bottom,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(l: f32, t: f32, r: f32, b: f32) -> Rect {
        Rect::new(l, t, r, b)
    }

    #[test]
    fn subtract_none_returns_the_original() {
        let pieces = subtract(rect(0.0, 0.0, 10.0, 10.0), rect(20.0, 20.0, 30.0, 30.0));
        assert_eq!(pieces, vec![rect(0.0, 0.0, 10.0, 10.0)]);
    }

    #[test]
    fn subtract_top_half_leaves_the_bottom() {
        let pieces = subtract(rect(0.0, 0.0, 10.0, 10.0), rect(0.0, 0.0, 10.0, 5.0));
        assert_eq!(pieces, vec![rect(0.0, 5.0, 10.0, 10.0)]);
    }

    #[test]
    fn subtract_full_cover_leaves_nothing() {
        let pieces = subtract(rect(0.0, 0.0, 10.0, 10.0), rect(-5.0, -5.0, 20.0, 20.0));
        assert!(pieces.is_empty());
    }

    #[test]
    fn subtract_center_leaves_four_bands() {
        let pieces = subtract(rect(0.0, 0.0, 10.0, 10.0), rect(3.0, 3.0, 7.0, 7.0));
        assert_eq!(pieces.len(), 4);
        let total: f32 = pieces.iter().map(|piece| piece.width() * piece.height()).sum();
        // 100 - 16 = 84, no overlap and no gap.
        assert!((total - 84.0).abs() < 0.01);
    }

    #[test]
    fn button_mask_maps_virtual_keys() {
        assert_eq!(buttons_from_wparam(0x0001), 1);
        assert_eq!(buttons_from_wparam(0x0002), 2);
        assert_eq!(buttons_from_wparam(0x0010), 4);
        assert_eq!(buttons_from_wparam(0x0001 | 0x0002 | 0x0010), 7);
    }
}
