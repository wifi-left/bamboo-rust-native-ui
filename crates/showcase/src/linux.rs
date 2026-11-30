// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Linux smoke page for the showcase.
//!
//! The full catalog needs native dialogs, tray and UIA, which are Windows-only
//! in this milestone. This page exercises the shared container, widgets,
//! software canvas, cosmic-text, the X11 host and the self-painted popup menus.
//! `--self-test` paints a few frames, opens and closes a menu, and exits
//! (suitable for `xvfb-run`).

use std::process::ExitCode;
use std::time::Duration;

use bamboo_native_ui::widgets::{Button, Label, TextEdit};
use bamboo_native_ui::{
    Event, Host, Menu, MenuDecision, MenuEvent, PaintCtx, Point, Rect, Size, ThemeSettings, Ui,
    WidgetId, WindowBuilder, WindowHandle,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Msg {
    Greet,
    Text(String),
    Menu,
}

struct App {
    ui: Ui<Msg>,
    clicks: u32,
    /// `--self-test` frame budget; `None` keeps the window open.
    limit: Option<u32>,
    frames: u32,
    /// Self-test observations of the popup lifecycle.
    menu_opened: bool,
    menu_closed: bool,
    menu_command: Option<u32>,
}

fn demo_menu() -> Menu {
    Menu::new()
        .shortcut_item(1, "播放(&P)", "Ctrl+P")
        .checked_item(2, "暂停(&S)", true)
        .separator()
        .submenu(
            "更多(&M)",
            Menu::new().item(3, "复制链接").disabled_item(4, "属性"),
        )
        .item(5, "退出(&Q)")
}

fn context_menu() -> Menu {
    Menu::new()
        .item(11, "复制(&C)")
        .item(12, "粘贴(&V)")
        .separator()
        .item(13, "全选(&A)")
}

impl App {
    fn new(limit: Option<u32>) -> Self {
        let mut ui = Ui::new();
        ui.add(Label::new("title", "Bamboo Native UI — Linux/X11"));
        ui.add(Label::new("status", "Software canvas + cosmic-text"));
        ui.add(Button::new("greet", "Say hello", Msg::Greet));
        ui.add(TextEdit::new("input", "type here", Msg::Text).painted());
        ui.add(Button::new("menu", "Open menu", Msg::Menu));
        ui.set_context_menu(WidgetId::new("input"), Some(context_menu()));
        Self {
            ui,
            clicks: 0,
            limit,
            frames: 0,
            menu_opened: false,
            menu_closed: false,
            menu_command: None,
        }
    }

    fn apply(&mut self, message: Msg) {
        match message {
            Msg::Greet => {
                self.clicks += 1;
                self.ui.set_label(
                    WidgetId::new("status"),
                    format!("Clicked {} time(s)", self.clicks),
                );
            }
            Msg::Text(text) => {
                self.ui.set_label(WidgetId::new("status"), format!("Text: {text}"));
            }
            Msg::Menu => {
                // Handled where the window is available.
            }
        }
    }

    fn show_menu(&mut self, window: &mut WindowHandle<'_>) {
        window.open_menu(
            WidgetId::new("menu"),
            demo_menu(),
            Point::new(32.0, 256.0),
            Some(Rect::from_xywh(32.0, 216.0, 160.0, 40.0)),
        );
    }
}

impl Host for App {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let background = ctx.painter.palette().background;
        for rect in ctx.dirty {
            ctx.canvas.fill_rect(*rect, background);
        }
        self.ui.paint(ctx);
    }

    fn resize(&mut self, size: Size, _dpi: f32, window: &mut WindowHandle<'_>) {
        self.ui.set_rect(
            WidgetId::new("title"),
            Rect::from_xywh(32.0, 28.0, size.width - 64.0, 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("status"),
            Rect::from_xywh(32.0, 76.0, size.width - 64.0, 28.0),
        );
        self.ui.set_rect(
            WidgetId::new("greet"),
            Rect::from_xywh(32.0, 120.0, 160.0, 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("input"),
            Rect::from_xywh(32.0, 176.0, (size.width - 64.0).max(240.0), 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("menu"),
            Rect::from_xywh(32.0, 216.0, 160.0, 40.0),
        );
        window.invalidate_all();
    }

    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        let handled = match *event {
            Event::PointerMove { pos, .. } => self.ui.pointer_move(pos, window),
            Event::PointerDown {
                pos,
                button,
                modifiers,
            } => self.ui.pointer_down_with(pos, button, modifiers, window),
            Event::PointerUp {
                pos,
                button,
                modifiers,
            } => self.ui.pointer_up_with(pos, button, modifiers, window),
            Event::Key(key) => self.ui.key(key, window),
            Event::Char(ch) => self.ui.char(ch, window),
            _ => false,
        };
        for message in self.ui.drain_messages() {
            if message == Msg::Menu {
                self.show_menu(window);
            } else {
                self.apply(message);
            }
        }
        self.ui.flush_damage(window);
        handled
    }

    fn menu_event(
        &mut self,
        event: &mut MenuEvent<'_>,
        window: &mut WindowHandle<'_>,
    ) -> MenuDecision {
        match event {
            MenuEvent::Opened { .. } => self.menu_opened = true,
            MenuEvent::Closed { command, .. } => {
                self.menu_closed = true;
                let text = match command {
                    Some(command) => format!("Menu closed: {command}"),
                    None => "Menu dismissed".to_string(),
                };
                self.ui.set_label(WidgetId::new("status"), text);
                window.invalidate_all();
            }
            _ => {}
        }
        MenuDecision::Pass
    }

    fn menu_command(&mut self, _widget: WidgetId, command: u32, window: &mut WindowHandle<'_>) {
        self.menu_command = Some(command);
        self.ui
            .set_label(WidgetId::new("status"), format!("Command {command}"));
        window.invalidate_all();
    }

    fn destroying(&mut self, _window: &mut WindowHandle<'_>) {
        // A stray `DestroyNotify` (a popup menu window) must never end the
        // loop: the smoke run only completes when the timer reached its frame
        // budget with the menu lifecycle finished.
        if self.limit.is_some() {
            assert!(
                self.menu_closed,
                "self-test: the event loop stopped before the menu lifecycle completed"
            );
        }
    }

    fn started(&mut self, window: &mut WindowHandle<'_>) {
        window.invalidate_all();
        if self.limit.is_some() {
            window.set_animation_timer(Some(Duration::from_millis(16)));
        }
    }

    fn timer(&mut self, window: &mut WindowHandle<'_>) {
        self.frames += 1;
        window.invalidate_all();
        let Some(limit) = self.limit else {
            return;
        };
        // The self-test opens the demo menu once; `BAMBOO_UI_MENU_TIMEOUT_MS`
        // makes it close itself so the smoke run stays unattended.
        if self.frames == 2 {
            self.show_menu(window);
        }
        if self.frames >= limit {
            assert!(
                self.menu_opened,
                "self-test: the popup menu never reached Opened"
            );
            assert!(
                self.menu_closed,
                "self-test: the popup menu never reached Closed"
            );
            eprintln!(
                "linux self-test: painted {} frames (menu lifecycle ok)",
                self.frames
            );
            window.request_close();
        }
    }
}

pub(crate) fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let self_test = args.iter().any(|arg| arg == "--self-test");
    let limit = self_test.then_some(4);
    if self_test {
        // SAFETY: the window (and its threads) do not exist yet, and this is
        // the only writer of the variable in this process. An explicit value
        // wins, so a manual run can keep the menu open for inspection.
        if std::env::var_os("BAMBOO_UI_MENU_TIMEOUT_MS").is_none() {
            unsafe {
                std::env::set_var("BAMBOO_UI_MENU_TIMEOUT_MS", "120");
            }
        }
    }
    let result = WindowBuilder::new(App::new(limit))
        .title("Bamboo Native UI — Linux smoke")
        .size(760.0, 520.0)
        .min_size(480.0, 360.0)
        .theme(ThemeSettings::default(), true)
        .run();
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bamboo: {error}");
            ExitCode::FAILURE
        }
    }
}
