// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Linux smoke page for the showcase.
//!
//! The full catalog needs native menus, dialogs, tray and UIA, which are
//! Windows-only in this milestone. This page exercises the shared container,
//! widgets, software canvas, cosmic-text and the X11 host, and `--self-test`
//! paints a few frames and exits (suitable for `xvfb-run`).

use std::process::ExitCode;
use std::time::Duration;

use bamboo_native_ui::widgets::{Button, Label, TextEdit};
use bamboo_native_ui::{
    Event, Host, PaintCtx, Rect, Size, ThemeSettings, Ui, WidgetId, WindowBuilder, WindowHandle,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Msg {
    Greet,
    Text(String),
}

struct App {
    ui: Ui<Msg>,
    clicks: u32,
    /// `--self-test` frame budget; `None` keeps the window open.
    limit: Option<u32>,
    frames: u32,
}

impl App {
    fn new(limit: Option<u32>) -> Self {
        let mut ui = Ui::new();
        ui.add(Label::new("title", "Bamboo Native UI — Linux/X11"));
        ui.add(Label::new("status", "Software canvas + cosmic-text"));
        ui.add(Button::new("greet", "Say hello", Msg::Greet));
        ui.add(TextEdit::new("input", "type here", Msg::Text).painted());
        Self {
            ui,
            clicks: 0,
            limit,
            frames: 0,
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
                self.ui.set_label(
                    WidgetId::new("status"),
                    format!("Text: {text}"),
                );
            }
        }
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
            self.apply(message);
        }
        self.ui.flush_damage(window);
        handled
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
        if let Some(limit) = self.limit {
            if self.frames >= limit {
                eprintln!("linux self-test: painted {} frames", self.frames);
                window.request_close();
            }
        }
    }
}

pub(crate) fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let self_test = args.iter().any(|arg| arg == "--self-test");
    let limit = self_test.then_some(4);
    let result = WindowBuilder::new(App::new(limit))
        .title("Bamboo Native UI — Linux smoke")
        .size(760.0, 480.0)
        .min_size(480.0, 320.0)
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
