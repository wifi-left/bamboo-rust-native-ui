// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Linux smoke page for the showcase.
//!
//! The same Linux page exercises X11 and Wayland. Its unattended smoke
//! checks popup menus, dialogs, tooltip display and shutdown.

use std::process::ExitCode;
use std::time::Duration;

use bamboo_native_ui::event::{MouseButton, PointerModifiers};
use bamboo_native_ui::dialog::{
    DialogId, DialogResult, FileDialog, MessageButtons, MessageDialog, MessageIcon,
};
use bamboo_native_ui::props::WidgetProps;
use bamboo_native_ui::widgets::{Button, Label, LevelMeter, MenuBar, Steps, TagGroup, TextEdit};
use bamboo_native_ui::{
    DragData, DropEffect, Event, Host, Menu, MenuDecision, MenuEvent, PaintCtx, Point, Rect, Size,
    ThemeSettings, Ui, WidgetId, WindowBuilder, WindowHandle,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Msg {
    Greet,
    Text(String),
    Step(usize),
    Tags(Vec<usize>),
    Menu,
    Dialog,
    TallMenu,
    /// A menu bar / menu button command.
    Command(u32),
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
    menu_opens: u32,
    menu_command: Option<u32>,
    /// Self-test observation of the dialog lifecycle.
    dialog_id: Option<DialogId>,
    dialog_finished: bool,
    file_id: Option<DialogId>,
    file_finished: bool,
    /// Edit-menu smoke: a synthetic secondary click on the field.
    edit_menu_sent: bool,
    /// Tall-menu smoke: a 40-row menu clamped to the work area.
    tall_menu_sent: bool,
    /// Menu-bar smoke: a synthetic click on the bar's first cell.
    bar_menu_sent: bool,
    /// Tooltip smoke: the synthetic hover starts after the edit menu closes.
    tooltip_hover_frame: Option<u32>,
    tooltip_seen_at: Option<u32>,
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

/// A menu taller than the screen: the popup clamps to the work area, shows
/// scroll indicators and scrolls with the wheel or keyboard.
fn tall_menu() -> Menu {
    let mut menu = Menu::new();
    for index in 1..=40 {
        menu = menu.item(index, format!("Item {index}"));
    }
    menu
}

fn menu_bar_model() -> MenuBar<Msg> {
    MenuBar::new("bar", Msg::Command)
        .item(
            "&File",
            Menu::new().item(21, "New").item(22, "Quit"),
        )
        .item(
            "&Edit",
            Menu::new().item(23, "Undo").item(24, "Redo"),
        )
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
        ui.add(menu_bar_model());
        let title = if cfg!(feature = "wayland") {
            "Bamboo Native UI — Wayland"
        } else {
            "Bamboo Native UI — X11"
        };
        ui.add(Label::new("title", title));
        ui.add(Label::new("status", "Software canvas + cosmic-text"));
        ui.add_with(
            Button::new("greet", "Say hello", Msg::Greet),
            WidgetProps::new().tooltip("Click to greet or drag Hello into the text field"),
        );
        // The field keeps its built-in Undo/Cut/Copy/Paste/Select All menu
        // (the application did not install one), which is the edit box menu.
        ui.add(TextEdit::new("input", "type here", Msg::Text).painted());
        ui.add(Button::new("menu", "Open menu", Msg::Menu));
        ui.add(Button::new("dialog", "Open dialog", Msg::Dialog));
        ui.add(Button::new("tall", "Tall menu", Msg::TallMenu));
        ui.add(Steps::new("steps", &["Select", "Mix", "Export"], 1, Msg::Step));
        ui.add(TagGroup::new("tags", &["Voice", "Piano", "Guitar"], Msg::Tags).checked(&[0, 2]));
        ui.add_with(
            LevelMeter::new("level", 2.0 / 3.0).peak(0.85),
            WidgetProps::new().expose(true),
        );
        ui.set_context_menu(WidgetId::new("greet"), Some(context_menu()));
        ui.set_drag_source(WidgetId::new("greet"), || Some(DragData::text("Hello")));
        ui.set_text_drop_target(WidgetId::new("input"), |text, _| Some(Msg::Text(text)));
        Self {
            ui,
            clicks: 0,
            limit,
            frames: 0,
            menu_opened: false,
            menu_closed: false,
            menu_opens: 0,
            menu_command: None,
            dialog_id: None,
            dialog_finished: false,
            file_id: None,
            file_finished: false,
            edit_menu_sent: false,
            tall_menu_sent: false,
            bar_menu_sent: false,
            tooltip_hover_frame: None,
            tooltip_seen_at: None,
        }
    }

    fn apply(&mut self, message: Msg) {
        match message {
            Msg::Step(index) => {
                self.ui.set_label(WidgetId::new("status"), format!("Step {} of 3", index + 1));
            }
            Msg::Tags(indices) => {
                self.ui.set_label(WidgetId::new("status"), format!("{} of 3 tracks", indices.len()));
                self.ui.set_value(WidgetId::new("level"), indices.len() as f32 / 3.0);
            }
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
            Msg::Command(command) => {
                self.ui
                    .set_label(WidgetId::new("status"), format!("Bar command {command}"));
            }
            Msg::Menu | Msg::Dialog | Msg::TallMenu => {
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

    fn show_tall_menu(&mut self, window: &mut WindowHandle<'_>) {
        window.open_menu(
            WidgetId::new("tall"),
            tall_menu(),
            Point::new(384.0, 408.0),
            Some(Rect::from_xywh(384.0, 224.0, 160.0, 40.0)),
        );
    }

    fn show_dialog(&mut self, window: &mut WindowHandle<'_>) {
        let text = "The message, font and color windows are the framework's own, and files go \
                    through the XDG portal; no GTK is involved.";
        let dialog = MessageDialog::new(text)
            .title("Linux 对话框")
            .instruction("无 GTK 的原生对话框")
            .icon(MessageIcon::Info)
            .buttons(MessageButtons::OkCancel);
        self.dialog_id = Some(window.show_dialog(dialog));
    }

    /// The portal picker without a portal reports a cancellation; a real
    /// desktop shows the system dialog instead.
    fn show_file_dialog(&mut self, window: &mut WindowHandle<'_>) {
        self.file_id = Some(window.show_dialog(FileDialog::open().title("选择文件").parallel()));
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
            WidgetId::new("bar"),
            Rect::from_xywh(32.0, 8.0, 420.0, 26.0),
        );
        self.ui.set_rect(
            WidgetId::new("title"),
            Rect::from_xywh(32.0, 44.0, size.width - 64.0, 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("status"),
            Rect::from_xywh(32.0, 92.0, size.width - 64.0, 28.0),
        );
        self.ui.set_rect(
            WidgetId::new("greet"),
            Rect::from_xywh(32.0, 128.0, 160.0, 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("input"),
            Rect::from_xywh(32.0, 184.0, (size.width - 64.0).max(240.0), 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("menu"),
            Rect::from_xywh(32.0, 224.0, 160.0, 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("dialog"),
            Rect::from_xywh(208.0, 224.0, 160.0, 40.0),
        );
        self.ui.set_rect(
            WidgetId::new("tall"),
            Rect::from_xywh(384.0, 224.0, 160.0, 40.0),
        );
        let width = (size.width - 88.0).max(0.0) * 0.5;
        self.ui.set_rect(WidgetId::new("steps"), Rect::from_xywh(32.0, 280.0, width, 56.0));
        self.ui.set_rect(WidgetId::new("tags"), Rect::from_xywh(56.0 + width, 280.0, width, 32.0));
        self.ui.set_rect(WidgetId::new("level"), Rect::from_xywh(56.0 + width, 322.0, width, 14.0));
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
            Event::PointerKind(kind) => {
                self.ui.set_pointer_kind(kind);
                false
            }
            Event::PointerDoubleClick { pos, button: MouseButton::Left } => self.ui.pointer_double_click(pos, window),
            Event::PointerLeave => {
                self.ui.pointer_leave(window);
                false
            }
            Event::LongPress { pos } => self.ui.long_press(pos, window),
            Event::Wheel { pos, delta_x, delta_y } => self.ui.wheel_xy(pos, delta_x, delta_y, window),
            Event::KeyUp(key) => self.ui.key_up(key, window),
            Event::Key(key) => self.ui.key(key, window),
            Event::Char(ch) => self.ui.char(ch, window),
            _ => false,
        };
        for message in self.ui.drain_messages() {
            match message {
                Msg::Menu => self.show_menu(window),
                Msg::Dialog => self.show_dialog(window),
                Msg::TallMenu => self.show_tall_menu(window),
                other => self.apply(other),
            }
        }
        window.set_cursor(self.ui.hover_cursor());
        self.ui.flush_damage(window);
        handled
    }

    fn menu_event(
        &mut self,
        event: &mut MenuEvent<'_>,
        window: &mut WindowHandle<'_>,
    ) -> MenuDecision {
        match event {
            MenuEvent::Opened { .. } => {
                self.menu_opened = true;
                self.menu_opens += 1;
            }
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

    fn drag_enter(
        &mut self,
        data: &DragData,
        pos: Point,
        window: &mut WindowHandle<'_>,
    ) -> DropEffect {
        self.ui.drag_enter(data, pos, window)
    }

    fn drag_over(
        &mut self,
        data: &DragData,
        pos: Point,
        window: &mut WindowHandle<'_>,
    ) -> DropEffect {
        self.ui.drag_over(data, pos, window)
    }

    fn drag_leave(&mut self, window: &mut WindowHandle<'_>) {
        self.ui.drag_leave(window);
    }

    fn drag_drop(
        &mut self,
        data: DragData,
        pos: Point,
        window: &mut WindowHandle<'_>,
    ) -> DropEffect {
        let effect = self.ui.drag_drop(data, pos, window);
        for message in self.ui.drain_messages() {
            self.apply(message);
        }
        self.ui.flush_damage(window);
        effect
    }

    fn drag_finished(&mut self, _effect: DropEffect, window: &mut WindowHandle<'_>) {
        self.ui.drag_finished(window);
    }

    // Forward X11 IBus and Wayland text-input events to the painted editor.
    fn ime_compose(&mut self, text: &str, cursor: usize, window: &mut WindowHandle<'_>) {
        self.ui.ime_compose(text, cursor, window);
    }

    fn ime_commit(&mut self, text: &str, window: &mut WindowHandle<'_>) {
        self.ui.ime_commit(text, window);
    }

    fn ime_delete_surrounding(
        &mut self,
        offset: i32,
        nchars: usize,
        window: &mut WindowHandle<'_>,
    ) {
        self.ui.ime_delete_surrounding(offset, nchars, window);
    }

    fn ime_surrounding(&mut self) -> Option<(String, usize, usize)> {
        self.ui.ime_surrounding()
    }

    fn menu_command(&mut self, widget: WidgetId, command: u32, window: &mut WindowHandle<'_>) {
        self.menu_command = Some(command);
        // The painted editor's built-in menu ids (Undo/Cut/Copy/Paste/Select
        // All) are reserved: `Ui` applies them to the widget.
        if self.ui.menu_command(widget, command, window) {
            for message in self.ui.drain_messages() {
                self.apply(message);
            }
            window.invalidate_all();
            return;
        }
        self.ui
            .set_label(WidgetId::new("status"), format!("Command {command}"));
        window.invalidate_all();
    }

    fn dialog_finished(
        &mut self,
        id: DialogId,
        result: DialogResult,
        window: &mut WindowHandle<'_>,
    ) {
        let text = if self.dialog_id == Some(id) {
            self.dialog_finished = true;
            match result {
                DialogResult::Message(Some(answer)) => format!("Dialog closed: {answer:?}"),
                _ => "Dialog dismissed".to_string(),
            }
        } else if self.file_id == Some(id) {
            self.file_finished = true;
            match result {
                DialogResult::File(Some(path)) => format!("Picked {path}"),
                _ => "File dialog canceled".to_string(),
            }
        } else {
            return;
        };
        self.ui.set_label(WidgetId::new("status"), text);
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
            assert!(
                self.dialog_finished,
                "self-test: the event loop stopped before the dialog result arrived"
            );
            assert!(
                self.file_finished,
                "self-test: the event loop stopped before the file dialog result arrived"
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
        // makes it close itself so the smoke run stays unattended. The message
        // dialog follows (its own window and thread) and
        // `BAMBOO_UI_DIALOG_TIMEOUT_MS` answers it.
        if self.frames == 2 {
            self.show_menu(window);
        }
        if self.frames == limit - 1 {
            self.show_file_dialog(window);
        }
        if self.frames == limit {
            self.show_dialog(window);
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
            if !self.dialog_finished || !self.file_finished {
                // The dialog runs on its own thread and reports through the
                // queue; keep ticking until it does, with a hard cap so a
                // stuck dialog fails the run instead of hanging it.
                assert!(
                    self.frames < limit + 300,
                    "self-test: the dialog result never arrived"
                );
                window.invalidate_all();
                return;
            }
            // Edit box menu: a secondary click on the field opens its
            // built-in Undo/Cut/Copy/Paste/Select All popup (the application
            // installed no menu of its own on the field). The popup closes
            // itself through `BAMBOO_UI_MENU_TIMEOUT_MS`.
            if !self.edit_menu_sent {
                self.edit_menu_sent = true;
                let pos = Point::new(100.0, 204.0);
                self.ui.pointer_down_with(
                    pos,
                    MouseButton::Right,
                    PointerModifiers::NONE,
                    window,
                );
                self.ui.pointer_up_with(
                    pos,
                    MouseButton::Right,
                    PointerModifiers::NONE,
                    window,
                );
                window.invalidate_all();
                return;
            }
            if self.menu_opens < 2 {
                assert!(
                    self.frames < limit + 300,
                    "self-test: the edit box menu never opened"
                );
                window.invalidate_all();
                return;
            }
            // A menu taller than the screen: the popup must open clamped to
            // the work area (scroll indicators, wheel/keyboard scrolling) and
            // close through the same timeout.
            if !self.tall_menu_sent {
                self.tall_menu_sent = true;
                self.show_tall_menu(window);
                window.invalidate_all();
                return;
            }
            if self.menu_opens < 3 {
                assert!(
                    self.frames < limit + 300,
                    "self-test: the tall menu never opened"
                );
                window.invalidate_all();
                return;
            }
            // The in-window `MenuBar` widget: a click on its first cell opens
            // that top-level menu through the chrome path.
            if !self.bar_menu_sent {
                self.bar_menu_sent = true;
                let pos = Point::new(52.0, 21.0);
                self.ui.pointer_down_with(
                    pos,
                    MouseButton::Left,
                    PointerModifiers::NONE,
                    window,
                );
                self.ui.pointer_up_with(
                    pos,
                    MouseButton::Left,
                    PointerModifiers::NONE,
                    window,
                );
                window.invalidate_all();
                return;
            }
            if self.menu_opens < 4 {
                assert!(
                    self.frames < limit + 300,
                    "self-test: the menu bar menu never opened"
                );
                window.invalidate_all();
                return;
            }
            // Tooltip lifecycle: hover the greet button (its 450 ms dwell is
            // ~28 frames), confirm the popup shows, move away and confirm it
            // hides.
            if self.tooltip_hover_frame.is_none() {
                self.tooltip_hover_frame = Some(self.frames);
                self.ui
                    .pointer_move(Point::new(112.0, 148.0), window);
                window.invalidate_all();
                return;
            }
            let hovered = self.tooltip_hover_frame.unwrap_or(self.frames);
            if self.tooltip_seen_at.is_none() {
                if self.frames.saturating_sub(hovered) >= 35 {
                    assert!(
                        window.tooltip_visible(),
                        "self-test: the tooltip never appeared"
                    );
                    self.tooltip_seen_at = Some(self.frames);
                    self.ui.pointer_move(Point::new(620.0, 420.0), window);
                    window.invalidate_all();
                } else {
                    window.invalidate_all();
                }
                return;
            }
            if self
                .frames
                .saturating_sub(self.tooltip_seen_at.unwrap_or(self.frames))
                >= 5
            {
                assert!(
                    !window.tooltip_visible(),
                    "self-test: the tooltip did not hide"
                );
                eprintln!(
                    "linux self-test: painted {} frames (menu + edit menu + tall menu + bar menu + dialog + tooltip lifecycle ok)",
                    self.frames
                );
                window.request_close();
            } else {
                window.invalidate_all();
            }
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
        if std::env::var_os("BAMBOO_UI_DIALOG_TIMEOUT_MS").is_none() {
            unsafe {
                std::env::set_var("BAMBOO_UI_DIALOG_TIMEOUT_MS", "120");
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
