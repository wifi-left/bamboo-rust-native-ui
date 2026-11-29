// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Linux/X11 platform layer.
//!
//! P1 only establishes the seam: the public `WindowBuilder`/`WindowHandle`
//! surface exists so the platform-neutral crate (and applications) compile on
//! Linux. The real X11 host, event loop, timers, clipboard and software canvas
//! land in P3. Every method here is a documented no-op or reports
//! `Unsupported` from [`WindowBuilder::run`].

use std::time::Duration;

use crate::backend::Renderer;
use crate::event::Cursor;
use crate::geometry::{Point, Rect, Size};
use crate::host::{Host, WindowVisualState};
use crate::menu::MenuBarModel;
use crate::theme::{Palette, ThemeSettings};
use crate::ui::UiHost;

use super::RunResult;

/// Marker for "a notch scrolls a page" in [`wheel_lines`].
pub const WHEEL_PAGE_LINES: f32 = 100.0;

/// Lines a wheel notch scrolls. X11 has no portable system setting; 3 lines
/// matches the Windows default and P3 may refine it from X resources.
pub fn wheel_lines() -> f32 {
    3.0
}

/// Builds and runs one native window.
///
/// P1 stores the configuration and reports `Unsupported`; the X11 host arrives
/// in P3.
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

    /// Kept for API parity with Windows; P3 wires it to the X11 surface.
    #[cfg(feature = "custom-backend")]
    pub fn custom_backend(
        mut self,
        backend: Box<dyn crate::backend::custom::CustomBackend>,
    ) -> Self {
        self.custom = Some(backend);
        self
    }

    pub fn window_hotkey(mut self, hotkey: crate::hotkey::Hotkey, command: u32) -> Self {
        if command != 0 && !self.window_hotkeys.iter().any(|(chord, _)| *chord == hotkey) {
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

    /// P3 implements the X11 host; P1 reports `Unsupported` without opening a
    /// window so a Linux build can be type-checked and tested headlessly.
    pub fn run(self) -> RunResult<i32> {
        let message = format!(
            "Linux/X11 window backend is not implemented yet (P3): title={:?} size={}x{} min={}x{} renderer={:?} app_id={:?} hotkeys={} owner={:?} menu_bar={}",
            self.title,
            self.size.width,
            self.size.height,
            self.min_size.width,
            self.min_size.height,
            self.renderer,
            self.app_id,
            self.window_hotkeys.len(),
            self.owner,
            self.menu_bar.is_some(),
        );
        let _ = (&self.theme, self.dark, &self.host);
        #[cfg(feature = "custom-backend")]
        let _ = &self.custom;
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, message))
    }
}

/// One window. P3 replaces the stub state with the X11 connection; the public
/// methods keep their Windows signatures so platform-neutral code compiles.
pub struct WindowHandle<'a> {
    state: &'a mut WindowState,
}

#[allow(dead_code)]
struct WindowState {
    size: Size,
    dpi: f32,
    #[allow(dead_code)]
    cursor: Cursor,
    palette: Palette,
    renderer: Renderer,
    visible: bool,
    active: bool,
    visual: WindowVisualState,
    position: Point,
}

impl WindowHandle<'_> {
    pub fn invalidate(&mut self, _rect: Rect) {}

    pub fn invalidate_all(&mut self) {}

    pub fn invalidate_force(&mut self, _rect: Rect) {}

    pub fn invalidate_all_force(&mut self) {}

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

    /// Raw native handle; Linux returns 0 until P3 exposes the X11 window id.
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
        self.state.dpi / 96.0
    }

    pub fn set_animation_timer(&mut self, _interval: Option<Duration>) {}

    pub fn set_cursor(&mut self, cursor: Cursor) {
        self.state.cursor = cursor;
    }

    pub fn request_close(&mut self) {}

    pub fn hide(&mut self) {
        self.state.visible = false;
    }

    pub fn minimize(&mut self) {
        self.state.visual = WindowVisualState::Minimized;
    }

    pub fn maximize(&mut self) {
        self.state.visual = WindowVisualState::Maximized;
    }

    pub fn restore(&mut self) {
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
        self.state.renderer
    }

    pub fn frame_position(&self) -> Point {
        self.state.position
    }

    pub fn show(&mut self) {
        self.state.visible = true;
    }

    pub fn set_title(&mut self, _title: &str) {}

    pub fn set_theme(&mut self, settings: ThemeSettings, dark: bool) {
        self.state.palette = Palette::new(&settings, dark);
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.state.palette = palette;
    }

    pub fn palette(&self) -> &Palette {
        &self.state.palette
    }

    pub fn quit(&mut self, _code: i32) {}
}

impl UiHost for WindowHandle<'_> {}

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
