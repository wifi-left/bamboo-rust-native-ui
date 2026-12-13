// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Native dialogs without GTK (P5i).
//!
//! - **Files and folders** go through the XDG Desktop Portal
//!   (`org.freedesktop.portal.FileChooser`). The portal host shows the system
//!   picker; a run without a portal (a bare X session, a container, Xvfb)
//!   reports a cancellation instead of failing. The request is wired before
//!   the method call (`handle_token` predicts the object path), so a portal
//!   that answers immediately cannot race the subscription.
//! - **Messages, fonts and colors** are the framework's own themed windows:
//!   an ordinary [`crate::platform::WindowBuilder`] window driven by the same
//!   widgets as the application, so no GTK dialog and no shell look. The
//!   color window is the shared one from [`crate::color_window`] (D118); the
//!   font window lists the families of the system font database.
//!
//! Every dialog body runs on the worker thread `WindowState::show_dialog`
//! spawns and posts its result through a [`DialogQueue`] (a queue plus the
//! self-pipe byte that wakes the X11 loop). The UI thread never enters a
//! dialog's loop.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedValue, Value};
use zbus::MatchRule;

use crate::backend::{FontWeight, TextAlign, TextStyle};
use crate::color::{Color, Rgba};
use crate::dialog::{
    ColorDialog, Dialog, DialogId, DialogParent, DialogResult, FileDialog, FileDialogMode,
    FontChoice, FontDialog, MessageAnswer, MessageButtons, MessageDefault, MessageDialog,
    MessageIcon,
};
use crate::event::{Cursor, Event, KeyCode};
use crate::geometry::{Rect, Size};
use crate::host::{Host, PaintCtx};
use crate::platform::{WindowBuilder, WindowHandle};
use crate::text::wrap_ranges;
use crate::theme::ThemeSettings;
use crate::ui::Ui;
use crate::widget::{Row, WidgetId};
use crate::widgets::{Button, ListView, NumberInput, Slider, Toggle};

const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FILE_CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const REQUEST_INTERFACE: &str = "org.freedesktop.portal.Request";

// ---------------------------------------------------------------------------
// Result queue (worker thread -> UI thread)
// ---------------------------------------------------------------------------

/// A closed dialog's result, posted from its worker thread.
pub(crate) struct DialogDone {
    pub(crate) id: DialogId,
    /// A modal dialog keeps the owner's input dropped until this arrives.
    pub(crate) modal: bool,
    pub(crate) result: DialogResult,
}

/// Queue of finished dialogs plus the pipe byte that wakes the X11 loop.
pub(crate) struct DialogQueue {
    done: Arc<Mutex<VecDeque<DialogDone>>>,
    wake: UnixStream,
}

impl DialogQueue {
    pub(crate) fn new(wake: UnixStream) -> Self {
        Self {
            done: Arc::new(Mutex::new(VecDeque::new())),
            wake,
        }
    }

    /// A handle for a dialog worker thread (the queue is shared, the pipe is
    /// duplicated).
    pub(crate) fn worker(&self) -> Option<Self> {
        self.wake.try_clone().ok().map(|wake| Self {
            done: self.done.clone(),
            wake,
        })
    }

    pub(crate) fn post(&self, done: DialogDone) {
        if let Ok(mut queue) = self.done.lock() {
            queue.push_back(done);
        }
        // Non-blocking: a full pipe already means the loop will wake.
        let mut wake = &self.wake;
        let _ = wake.write(&[1u8]);
    }

    pub(crate) fn drain(&self) -> Vec<DialogDone> {
        self.done
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Worker-thread entry
// ---------------------------------------------------------------------------

/// Show `dialog` on the current (worker) thread. Blocks until it closes.
///
/// `parent` is the owner window (an X11 id or a Wayland xdg-foreign handle);
/// a modal dialog is transient for it and the owner's loop drops its input
/// until the result arrives.
pub(crate) fn show(
    dialog: &Dialog,
    parent: Option<DialogParent>,
    modal: bool,
    theme: &ThemeSettings,
    dark: bool,
) -> DialogResult {
    match dialog {
        Dialog::Message(dialog) => DialogResult::Message(show_message(dialog, parent, modal, theme, dark)),
        Dialog::File(dialog) => {
            let paths = portal_file(dialog, parent.as_ref(), modal);
            if dialog.returns_multiple() {
                DialogResult::Files(paths)
            } else {
                DialogResult::File(paths.and_then(|paths| paths.into_iter().next()))
            }
        }
        Dialog::Font(dialog) => DialogResult::Font(show_font(dialog, parent, modal, theme, dark)),
        Dialog::Color(dialog) => DialogResult::Color(show_color_dialog(dialog, parent, modal, theme, dark)),
        Dialog::ColorWindow(dialog) => DialogResult::ColorWindow(crate::color_window::show(
            parent,
            modal,
            dialog,
            theme,
            dark,
        )),
    }
}

/// The portal's `parent_window` option for the current backend.
fn portal_parent(parent: Option<&DialogParent>) -> String {
    match parent {
        #[cfg(not(feature = "wayland"))]
        Some(DialogParent::Raw(id)) => format!("x11:{id}"),
        #[cfg(feature = "wayland")]
        Some(DialogParent::Wayland(handle)) => format!("wayland:{handle}"),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// XDG portal FileChooser
// ---------------------------------------------------------------------------

/// A token unique within the process; the portal requires it in the object
/// path it answers on.
fn request_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!(
        "bamboo_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The `Request` object path the portal answers on for this sender and token.
fn request_path(unique: &str, token: &str) -> String {
    let sender = unique.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

/// The options map of an `OpenFile`/`SaveFile` call.
fn file_options(dialog: &FileDialog, token: &str, modal: bool) -> HashMap<&'static str, Value<'static>> {
    let mut options: HashMap<&'static str, Value<'static>> = HashMap::new();
    options.insert("handle_token", Value::from(token.to_string()));
    options.insert("modal", Value::from(modal));
    if dialog.returns_multiple() {
        options.insert("multiple", Value::from(true));
    }
    if dialog.mode == FileDialogMode::Folder {
        options.insert("directory", Value::from(true));
    }
    if let Some(name) = &dialog.initial_name {
        options.insert("current_name", Value::from(name.clone()));
    }
    if let Some(directory) = &dialog.initial_dir {
        // A byte string of the absolute path (NUL-terminated is the
        // convention the portal examples use).
        let mut bytes = directory.as_bytes().to_vec();
        bytes.push(0);
        options.insert("current_folder", Value::from(bytes));
    }
    let filters: Vec<(String, Vec<(u32, String)>)> = dialog
        .filters
        .iter()
        .map(|filter| {
            let globs: Vec<(u32, String)> = filter
                .pattern
                .split(';')
                .map(str::trim)
                .filter(|glob| !glob.is_empty())
                // 0 is `glob`, the only filter kind the portal defines.
                .map(|glob| (0u32, glob.to_string()))
                .collect();
            (filter.label.clone(), globs)
        })
        .collect();
    if !filters.is_empty() {
        options.insert("filters", Value::from(filters));
    }
    options
}

/// Pick files/folders through the XDG portal. Returns the chosen paths.
fn portal_file(dialog: &FileDialog, parent: Option<&DialogParent>, modal: bool) -> Option<Vec<String>> {
    let connection = Connection::session().ok()?;
    portal_file_on(&connection, dialog, parent, modal)
}

fn portal_file_on(
    connection: &Connection,
    dialog: &FileDialog,
    parent: Option<&DialogParent>,
    modal: bool,
) -> Option<Vec<String>> {
    let token = request_token();
    let unique = connection.unique_name()?.to_string();
    let path = request_path(&unique, &token);
    // Subscribe before the call: the portal may answer synchronously.
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(REQUEST_INTERFACE)
        .ok()?
        .member("Response")
        .ok()?
        .path(path.as_str())
        .ok()?
        .build();
    let mut responses = MessageIterator::for_match_rule(rule, connection, None).ok()?;

    let method = if dialog.mode == FileDialogMode::Save {
        "SaveFile"
    } else {
        "OpenFile"
    };
    let parent_window = portal_parent(parent);
    let options = file_options(dialog, &token, modal);
    let reply = connection.call_method(
        Some(PORTAL_SERVICE),
        PORTAL_PATH,
        Some(FILE_CHOOSER),
        method,
        &(parent_window.as_str(), dialog.title.as_str(), options),
    );
    reply.ok()?;

    let message = responses.next()?.ok()?;
    let body = message.body();
    let (code, results): (u32, HashMap<String, OwnedValue>) = body.deserialize().ok()?;
    if code != 0 {
        return None;
    }
    let uris = results.get("uris")?;
    let uris: Vec<String> = Vec::try_from(uris.try_clone().ok()?).ok()?;
    let paths: Vec<String> = uris
        .iter()
        .filter_map(|uri| super::file_uri_path(uri))
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    (!paths.is_empty()).then_some(paths)
}

// ---------------------------------------------------------------------------
// Themed windows
// ---------------------------------------------------------------------------

/// Open a themed dialog window and block until it closes.
fn run_window(host: impl Host + 'static, title: &str, size: (f32, f32), parent: Option<DialogParent>, modal: bool, theme: &ThemeSettings, dark: bool) -> bool {
    let mut builder = WindowBuilder::new(host)
        .title(title)
        .size(size.0, size.1)
        .min_size(size.0.min(420.0), 180.0)
        .theme(theme.clone(), dark)
        .modal(modal)
        .ime(false);
    match parent {
        #[cfg(not(feature = "wayland"))]
        Some(DialogParent::Raw(owner)) => {
            builder = builder.owner(owner);
        }
        #[cfg(feature = "wayland")]
        Some(DialogParent::Wayland(handle)) => {
            builder = builder.wayland_parent(handle);
        }
        None => {}
    }
    match builder.run() {
        Ok(_) => true,
        Err(error) => {
            if std::env::var_os("BAMBOO_UI_DEBUG").is_some() {
                eprintln!("bamboo-ui: {title} window failed: {error}");
            }
            false
        }
    }
}

// --- message ---------------------------------------------------------------

const MSG_W: f32 = 480.0;
const MSG_H: f32 = 236.0;
const MSG_PAD: f32 = 24.0;
const MSG_BUTTON_W: f32 = 106.0;
const MSG_BUTTON_H: f32 = 34.0;
const MSG_BUTTON_GAP: f32 = 10.0;
const MSG_ICON: f32 = 36.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Msg {
    Press(usize),
}

/// The buttons a message dialog shows, in reading order.
fn message_plan(dialog: &MessageDialog) -> Vec<(String, MessageAnswer)> {
    if !dialog.custom_buttons.is_empty() {
        return dialog
            .custom_buttons
            .iter()
            .map(|button| {
                (
                    button.label().replace('&', ""),
                    MessageAnswer::Custom(button.command()),
                )
            })
            .collect();
    }
    let (ok, cancel, yes, no, retry, abort, ignore) = (
        ("确定", MessageAnswer::Ok),
        ("取消", MessageAnswer::Cancel),
        ("是", MessageAnswer::Yes),
        ("否", MessageAnswer::No),
        ("重试", MessageAnswer::Retry),
        ("中止", MessageAnswer::Abort),
        ("忽略", MessageAnswer::Ignore),
    );
    let entries = match dialog.buttons {
        MessageButtons::Ok => vec![ok],
        MessageButtons::OkCancel => vec![ok, cancel],
        MessageButtons::YesNo => vec![yes, no],
        MessageButtons::YesNoCancel => vec![yes, no, cancel],
        MessageButtons::RetryCancel => vec![retry, cancel],
        MessageButtons::AbortRetryIgnore => vec![abort, retry, ignore],
    };
    entries
        .into_iter()
        .map(|(label, answer)| (label.to_string(), answer))
        .collect()
}

/// The default button index, clamped to the actual set.
fn default_button_index(dialog: &MessageDialog, count: usize) -> usize {
    let wanted = match dialog.default_button {
        MessageDefault::First => 0,
        MessageDefault::Second => 1,
        MessageDefault::Third => 2,
    };
    wanted.min(count.saturating_sub(1))
}

fn show_message(
    dialog: &MessageDialog,
    parent: Option<DialogParent>,
    modal: bool,
    theme: &ThemeSettings,
    dark: bool,
) -> Option<MessageAnswer> {
    let result: Rc<RefCell<Option<MessageAnswer>>> = Rc::new(RefCell::new(None));
    let host = MessageHost::new(dialog, result.clone());
    let title = if dialog.title.is_empty() {
        "提示"
    } else {
        dialog.title.as_str()
    };
    if !run_window(host, title, (MSG_W, MSG_H), parent, modal, theme, dark) {
        return None;
    }
    let answer = *result.borrow();
    answer
}

struct MessageHost {
    ui: Ui<Msg>,
    instruction: String,
    text: String,
    icon: MessageIcon,
    buttons: Vec<(String, MessageAnswer)>,
    default: usize,
    result: Rc<RefCell<Option<MessageAnswer>>>,
    size: Size,
    /// `BAMBOO_UI_DIALOG_TIMEOUT_MS`: answer the default button by itself.
    /// A message box normally waits for the user; the Linux smoke test uses
    /// this to stay unattended.
    deadline: Option<std::time::Instant>,
}

impl MessageHost {
    fn new(dialog: &MessageDialog, result: Rc<RefCell<Option<MessageAnswer>>>) -> Self {
        let buttons = message_plan(dialog);
        let default = default_button_index(dialog, buttons.len());
        let mut ui: Ui<Msg> = Ui::new();
        for (index, (label, _)) in buttons.iter().enumerate() {
            let id = button_id(index);
            let mut button = Button::new(id, label.clone(), Msg::Press(index));
            if index == default {
                button = button.primary();
            }
            ui.add(button);
        }
        Self {
            ui,
            instruction: dialog.instruction.clone(),
            text: dialog.text.clone(),
            icon: dialog.icon,
            buttons,
            default,
            result,
            size: Size::new(MSG_W, MSG_H),
            deadline: std::env::var("BAMBOO_UI_DIALOG_TIMEOUT_MS")
                .ok()
                .and_then(|millis| millis.parse::<u64>().ok())
                .map(|millis| std::time::Instant::now() + std::time::Duration::from_millis(millis)),
        }
    }

    fn layout(&mut self, window: &mut WindowHandle<'_>) {
        let size = self.size;
        let button_y = size.height - MSG_PAD - MSG_BUTTON_H;
        // Buttons read left to right in the platform's order, the block
        // right-aligned; the default button is the leftmost of the set.
        let count = self.buttons.len().max(1) as f32;
        let block = count * MSG_BUTTON_W + (count - 1.0) * MSG_BUTTON_GAP;
        let mut left = size.width - MSG_PAD - block;
        for index in 0..self.buttons.len() {
            self.ui.set_rect(
                WidgetId::new(button_id(index)),
                Rect::from_xywh(left, button_y, MSG_BUTTON_W, MSG_BUTTON_H),
            );
            left += MSG_BUTTON_W + MSG_BUTTON_GAP;
        }
        window.invalidate_all();
    }

    fn answer(&mut self, index: usize, window: &mut WindowHandle<'_>) {
        if let Some((_, answer)) = self.buttons.get(index) {
            *self.result.borrow_mut() = Some(*answer);
        }
        window.quit(0);
    }
}

fn button_id(index: usize) -> &'static str {
    const IDS: [&str; 6] = ["msg_0", "msg_1", "msg_2", "msg_3", "msg_4", "msg_5"];
    IDS[index.min(IDS.len() - 1)]
}

fn icon_paint(icon: MessageIcon, palette: &crate::theme::Palette) -> (Color, &'static str) {
    match icon {
        MessageIcon::Info => (palette.accent, "i"),
        MessageIcon::Warning => (Color::rgb([214, 155, 40]), "!"),
        MessageIcon::Error => (Color::rgb([203, 71, 71]), "×"),
        MessageIcon::Question => (palette.accent, "?"),
    }
}

/// Draw wrapped text into `rect`; returns the height the lines used.
fn draw_wrapped(
    painter: &crate::painter::Painter,
    canvas: &mut dyn crate::backend::Canvas,
    rect: Rect,
    text: &str,
    style: &TextStyle,
    color: Color,
) -> f32 {
    if text.is_empty() || rect.width() <= 0.0 {
        return 0.0;
    }
    let lines = {
        let mut measure = |part: &str| canvas.measure_text(part, style).width;
        wrap_ranges(text, rect.width(), &mut measure)
    };
    let line_h = style.size * 1.4;
    for (index, &(start, end)) in lines.iter().enumerate() {
        let top = rect.top + index as f32 * line_h;
        if top + line_h > rect.bottom + 0.5 {
            break;
        }
        let line = Rect::from_xywh(rect.left, top, rect.width(), line_h);
        painter.text(canvas, line, &text[start..end], style, TextAlign::Left, color);
    }
    lines.len() as f32 * line_h
}

impl Host for MessageHost {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let palette = *ctx.painter.palette();
        for rect in ctx.dirty {
            ctx.canvas.fill_rect(*rect, palette.background);
        }
        let icon_rect = Rect::from_xywh(MSG_PAD, MSG_PAD, MSG_ICON, MSG_ICON);
        let (color, mark) = icon_paint(self.icon, &palette);
        ctx.painter.circle(ctx.canvas, icon_rect, color);
        let mut mark_style = ctx.painter.ui_style(20.0);
        mark_style.weight = FontWeight::Bold;
        ctx.painter.text(
            ctx.canvas,
            icon_rect,
            mark,
            &mark_style,
            TextAlign::Center,
            palette.accent_text,
        );

        let left = MSG_PAD + MSG_ICON + 16.0;
        let width = self.size.width - MSG_PAD - left;
        let mut top = MSG_PAD - 2.0;
        if !self.instruction.is_empty() {
            let mut style = ctx.painter.ui_style(15.0);
            style.weight = FontWeight::Semibold;
            let rect = Rect::from_xywh(left, top, width, self.size.height / 2.0);
            top += draw_wrapped(ctx.painter, ctx.canvas, rect, &self.instruction, &style, palette.text) + 4.0;
        }
        if !self.text.is_empty() {
            let body = ctx.painter.body().clone();
            let rect = Rect::from_xywh(
                left,
                top,
                width,
                (self.size.height - MSG_PAD - MSG_BUTTON_H - 8.0 - top).max(0.0),
            );
            draw_wrapped(ctx.painter, ctx.canvas, rect, &self.text, &body, palette.text);
        }
        self.ui.paint(ctx);
    }

    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        let handled = match *event {
            Event::PointerMove { pos, .. } => {
                self.ui.pointer_move(pos, window);
                window.set_cursor(self.ui.hover_cursor());
                true
            }
            Event::PointerLeave => {
                self.ui.pointer_leave(window);
                window.set_cursor(Cursor::Arrow);
                true
            }
            Event::PointerDown { pos, button, modifiers } => {
                self.ui.pointer_down_with(pos, button, modifiers, window);
                true
            }
            Event::PointerUp { pos, button, modifiers } => {
                self.ui.pointer_up_with(pos, button, modifiers, window);
                true
            }
            Event::Key(key) => {
                let handled = self.ui.key(key, window);
                if !handled && key.code == KeyCode::Escape {
                    // Escape and the title-bar close report Cancel.
                    *self.result.borrow_mut() = Some(MessageAnswer::Cancel);
                    window.quit(0);
                    return true;
                }
                handled
            }
            Event::KeyUp(key) => self.ui.key_up(key, window),
            Event::Char(ch) => self.ui.char(ch, window),
            _ => false,
        };
        for message in self.ui.drain_messages() {
            let Msg::Press(index) = message;
            self.answer(index, window);
        }
        self.ui.flush_damage(window);
        handled
    }

    fn resize(&mut self, size: Size, _dpi: f32, window: &mut WindowHandle<'_>) {
        self.size = size;
        self.layout(window);
    }

    fn started(&mut self, window: &mut WindowHandle<'_>) {
        self.ui.set_focus(WidgetId::new(button_id(self.default)), window);
        self.ui.flush_damage(window);
        if self.deadline.is_some() {
            window.set_animation_timer(Some(std::time::Duration::from_millis(16)));
        }
    }

    fn timer(&mut self, window: &mut WindowHandle<'_>) {
        if let Some(deadline) = self.deadline {
            if std::time::Instant::now() >= deadline {
                self.deadline = None;
                self.answer(self.default, window);
            }
        }
    }

    /// Closing the window (the title-bar close) is a Cancel, like the native
    /// message boxes; the result is already set when a button closed it.
    fn destroying(&mut self, _window: &mut WindowHandle<'_>) {
        if self.result.borrow().is_none() {
            *self.result.borrow_mut() = Some(MessageAnswer::Cancel);
        }
    }
}

// --- font ------------------------------------------------------------------

const FONT_W: f32 = 580.0;
const FONT_H: f32 = 460.0;
const FONT_PAD: f32 = 24.0;
const FONT_LIST_W: f32 = 300.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum FontMsg {
    Preview,
    Bold(bool),
    Italic(bool),
    Size(i64),
    Ok,
    Cancel,
}

/// The installed font families, read once from cosmic-text's font database.
fn font_families() -> &'static [String] {
    static FAMILIES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FAMILIES.get_or_init(|| {
        let mut system = cosmic_text::FontSystem::new();
        let mut names = BTreeSet::new();
        for face in system.db_mut().faces() {
            if let Some((family, _)) = face.families.first() {
                if !family.trim().is_empty() {
                    names.insert(family.clone());
                }
            }
        }
        names.into_iter().collect()
    })
}

fn show_font(
    dialog: &FontDialog,
    parent: Option<DialogParent>,
    modal: bool,
    theme: &ThemeSettings,
    dark: bool,
) -> Option<FontChoice> {
    let result: Rc<RefCell<Option<FontChoice>>> = Rc::new(RefCell::new(None));
    let host = FontHost::new(dialog, result.clone());
    if !run_window(host, "字体", (FONT_W, FONT_H), parent, modal, theme, dark) {
        return None;
    }
    let choice = result.borrow().clone();
    choice
}

struct FontHost {
    ui: Ui<FontMsg>,
    families: &'static [String],
    family: usize,
    size: f32,
    bold: bool,
    italic: bool,
    result: Rc<RefCell<Option<FontChoice>>>,
    window: Size,
}

impl FontHost {
    fn new(dialog: &FontDialog, result: Rc<RefCell<Option<FontChoice>>>) -> Self {
        let families = font_families();
        let initial = dialog.initial.clone().unwrap_or_else(|| FontChoice::new(
            families.first().cloned().unwrap_or_default(),
            13.0,
        ));
        let family = families
            .iter()
            .position(|name| *name == initial.family)
            .unwrap_or(0);
        let mut ui: Ui<FontMsg> = Ui::new();
        ui.add(
            ListView::new("font_list")
                .row_height(30.0)
                .empty_text("没有可用字体")
                .on_activate(|_| FontMsg::Preview)
                .on_click(|_| Some(FontMsg::Preview)),
        );
        let rows: Vec<Row> = families.iter().map(|name| Row::new(name.clone())).collect();
        ui.set_rows(WidgetId::new("font_list"), rows);
        ui.set_selected(WidgetId::new("font_list"), family);
        ui.add(Toggle::new("font_bold", "粗体", initial.bold, FontMsg::Bold));
        ui.add(Toggle::new("font_italic", "斜体", initial.italic, FontMsg::Italic));
        ui.add(
            Slider::new("font_size", initial.size, 6.0..=72.0, |value| {
                FontMsg::Size(value.round() as i64)
            })
            .discrete(1.0)
            .on_drag(|value| FontMsg::Size(value.round() as i64)),
        );
        ui.add(NumberInput::new("font_size_n", initial.size.round() as i64, 6..=72, |value| {
            FontMsg::Size(value)
        }));
        ui.add(Button::new("font_cancel", "取消", FontMsg::Cancel));
        ui.add(Button::new("font_ok", "确定", FontMsg::Ok).primary());
        Self {
            ui,
            families,
            family,
            size: initial.size,
            bold: initial.bold,
            italic: initial.italic,
            result,
            window: Size::new(FONT_W, FONT_H),
        }
    }

    fn current(&self) -> FontChoice {
        FontChoice {
            family: self
                .families
                .get(self.family)
                .cloned()
                .unwrap_or_default(),
            size: self.size,
            bold: self.bold,
            italic: self.italic,
        }
    }

    fn layout(&mut self, window: &mut WindowHandle<'_>) {
        let size = self.window;
        let right = size.width - FONT_PAD;
        let right_col = FONT_PAD + FONT_LIST_W + 20.0;
        let buttons_y = size.height - FONT_PAD - 36.0;
        self.ui.set_rect(
            WidgetId::new("font_list"),
            Rect::from_xywh(
                FONT_PAD,
                FONT_PAD,
                FONT_LIST_W,
                buttons_y - FONT_PAD - 12.0,
            ),
        );
        self.ui.set_rect(
            WidgetId::new("font_bold"),
            Rect::from_xywh(right_col, FONT_PAD + 120.0, 150.0, 34.0),
        );
        self.ui.set_rect(
            WidgetId::new("font_italic"),
            Rect::from_xywh(right_col + 160.0, FONT_PAD + 120.0, 150.0, 34.0),
        );
        let number_w = 64.0;
        self.ui.set_rect(
            WidgetId::new("font_size"),
            Rect::from_xywh(
                right_col,
                FONT_PAD + 170.0,
                right - number_w - 8.0 - right_col,
                32.0,
            ),
        );
        self.ui.set_rect(
            WidgetId::new("font_size_n"),
            Rect::from_xywh(right - number_w, FONT_PAD + 170.0, number_w, 32.0),
        );
        self.ui.set_rect(
            WidgetId::new("font_cancel"),
            Rect::from_xywh(right - 140.0 - 12.0 - 140.0, buttons_y, 140.0, 36.0),
        );
        self.ui.set_rect(
            WidgetId::new("font_ok"),
            Rect::from_xywh(right - 140.0, buttons_y, 140.0, 36.0),
        );
        window.invalidate_all();
    }

    fn apply(&mut self, message: FontMsg, window: &mut WindowHandle<'_>) {
        match message {
            FontMsg::Preview => {
                if let Some(row) = self
                    .ui
                    .with_widget::<ListView<FontMsg>, _>(WidgetId::new("font_list"), |list| {
                        list.selected_row()
                    })
                {
                    self.family = row.min(self.families.len().saturating_sub(1));
                }
            }
            FontMsg::Bold(bold) => self.bold = bold,
            FontMsg::Italic(italic) => self.italic = italic,
            FontMsg::Size(size) => {
                self.size = size.clamp(6, 72) as f32;
                self.ui.set_value(WidgetId::new("font_size"), self.size);
                self.ui.set_number(WidgetId::new("font_size_n"), self.size as i64);
            }
            FontMsg::Ok => {
                *self.result.borrow_mut() = Some(self.current());
                window.quit(0);
            }
            FontMsg::Cancel => {
                *self.result.borrow_mut() = None;
                window.quit(0);
            }
        }
    }
}

impl Host for FontHost {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let palette = *ctx.painter.palette();
        for rect in ctx.dirty {
            ctx.canvas.fill_rect(*rect, palette.background);
        }
        let right_col = FONT_PAD + FONT_LIST_W + 20.0;
        let right = self.window.width - FONT_PAD;
        ctx.painter.text(
            ctx.canvas,
            Rect::from_xywh(FONT_PAD, FONT_PAD - 18.0, FONT_LIST_W, 16.0),
            "字体",
            ctx.painter.small(),
            TextAlign::Left,
            palette.muted,
        );
        // The preview: the chosen family, size and style.
        let sample = Rect::from_xywh(right_col, FONT_PAD, right - right_col, 100.0);
        ctx.painter.round_rect(ctx.canvas, sample, 8.0, palette.panel);
        let mut style = ctx.painter.ui_style(self.size.min(40.0));
        style.face = crate::backend::FontFace::Named(std::sync::Arc::from(
            self.families
                .get(self.family)
                .map(String::as_str)
                .unwrap_or("sans-serif"),
        ));
        style.weight = if self.bold {
            FontWeight::Bold
        } else {
            FontWeight::Normal
        };
        style.italic = self.italic;
        let inner = Rect::from_xywh(sample.left + 12.0, sample.top, sample.width() - 24.0, sample.height());
        ctx.painter.text(
            ctx.canvas,
            inner,
            "Aa 字体预览 123",
            &style,
            TextAlign::Center,
            palette.text,
        );
        ctx.painter.text(
            ctx.canvas,
            Rect::from_xywh(right_col, FONT_PAD + 148.0, right - right_col, 16.0),
            "字号",
            ctx.painter.small(),
            TextAlign::Left,
            palette.muted,
        );
        self.ui.paint(ctx);
    }

    fn event(&mut self, event: &Event, window: &mut WindowHandle<'_>) -> bool {
        let handled = match *event {
            Event::PointerMove { pos, .. } => {
                self.ui.pointer_move(pos, window);
                window.set_cursor(self.ui.hover_cursor());
                true
            }
            Event::PointerLeave => {
                self.ui.pointer_leave(window);
                window.set_cursor(Cursor::Arrow);
                true
            }
            Event::PointerDown { pos, button, modifiers } => {
                self.ui.pointer_down_with(pos, button, modifiers, window);
                true
            }
            Event::PointerUp { pos, button, modifiers } => {
                self.ui.pointer_up_with(pos, button, modifiers, window);
                true
            }
            Event::PointerDoubleClick { pos, .. } => {
                self.ui.pointer_double_click(pos, window);
                true
            }
            Event::Wheel { pos, delta_x, delta_y } => {
                self.ui.wheel_xy(pos, delta_x, delta_y, window)
            }
            Event::Key(key) => {
                let handled = self.ui.key(key, window);
                if !handled && key.code == KeyCode::Escape {
                    self.apply(FontMsg::Cancel, window);
                    return true;
                }
                handled
            }
            Event::KeyUp(key) => self.ui.key_up(key, window),
            Event::Char(ch) => self.ui.char(ch, window),
            _ => false,
        };
        for message in self.ui.drain_messages() {
            self.apply(message, window);
        }
        self.ui.flush_damage(window);
        handled
    }

    fn resize(&mut self, size: Size, _dpi: f32, window: &mut WindowHandle<'_>) {
        self.window = size;
        self.layout(window);
    }

    fn started(&mut self, window: &mut WindowHandle<'_>) {
        self.ui.set_focus(WidgetId::new("font_list"), window);
        self.ui.flush_damage(window);
    }
}

// --- color -----------------------------------------------------------------

/// The system color chooser without GTK: the framework's own color window.
/// The shell's 16 custom-color wells are a Windows concept, so the dialog's
/// `custom_colors` seed is ignored here.
fn show_color_dialog(
    dialog: &ColorDialog,
    parent: Option<DialogParent>,
    modal: bool,
    theme: &ThemeSettings,
    dark: bool,
) -> Option<Color> {
    let initial = Rgba::new(dialog.initial.unwrap_or(Color::new(0, 0, 0)), 255);
    crate::color_window::show(
        parent,
        modal,
        &crate::dialog::ColorWindow::new(initial),
        theme,
        dark,
    )
    .map(|rgba| rgba.color)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    use zbus::interface;
    use zbus::zvariant::OwnedObjectPath;

    #[test]
    fn request_paths_follow_the_portal_convention() {
        assert_eq!(
            request_path(":1.42", "bamboo_9_1"),
            "/org/freedesktop/portal/desktop/request/1_42/bamboo_9_1"
        );
        assert_ne!(request_token(), request_token());
    }

    #[test]
    fn portal_parent_uses_the_backend_prefix() {
        assert_eq!(portal_parent(None), "");
        #[cfg(not(feature = "wayland"))]
        assert_eq!(portal_parent(Some(&DialogParent::Raw(7))), "x11:7");
        #[cfg(feature = "wayland")]
        assert_eq!(
            portal_parent(Some(&DialogParent::Wayland("abc".to_string()))),
            "wayland:abc"
        );
    }

    #[test]
    fn open_options_carry_multiple_filters_and_folder_mode() {
        let dialog = FileDialog::open()
            .title("打开音频")
            .filter("音频", "*.mp3; *.flac")
            .filter("所有文件", "*")
            .multi_select(true);
        let options = file_options(&dialog, "tok", true);
        assert_eq!(options.get("handle_token"), Some(&Value::from("tok")));
        assert_eq!(options.get("multiple"), Some(&Value::from(true)));
        assert_eq!(options.get("modal"), Some(&Value::from(true)));
        assert!(!options.contains_key("directory"));
        let filters: Vec<(String, Vec<(u32, String)>)> =
            Vec::try_from(options.get("filters").unwrap().try_clone().unwrap()).unwrap();
        assert_eq!(filters.len(), 2);
        assert_eq!(
            filters[0],
            (
                "音频".to_string(),
                vec![(0, "*.mp3".to_string()), (0, "*.flac".to_string())]
            )
        );

        let folder = FileDialog::folder().initial_dir("/home/u/Music");
        let options = file_options(&folder, "tok", false);
        assert_eq!(options.get("directory"), Some(&Value::from(true)));
        assert!(!options.contains_key("multiple"));
        let bytes: Vec<u8> = Vec::try_from(options.get("current_folder").unwrap().try_clone().unwrap()).unwrap();
        assert_eq!(bytes, b"/home/u/Music\0");

        let save = FileDialog::save().initial_name("song.mp3");
        let options = file_options(&save, "tok", true);
        assert_eq!(options.get("current_name"), Some(&Value::from("song.mp3")));
    }

    #[test]
    fn message_plans_match_the_standard_sets_and_custom_buttons() {
        let ok = message_plan(&MessageDialog::new("x"));
        assert_eq!(ok, vec![("确定".to_string(), MessageAnswer::Ok)]);
        let yes_no_cancel =
            message_plan(&MessageDialog::new("x").buttons(MessageButtons::YesNoCancel));
        assert_eq!(
            yes_no_cancel.iter().map(|(_, answer)| *answer).collect::<Vec<_>>(),
            vec![MessageAnswer::Yes, MessageAnswer::No, MessageAnswer::Cancel]
        );
        let custom = MessageDialog::new("x")
            .button("保存(&S)", 501)
            .button("放弃(&D)", 502);
        let plan = message_plan(&custom);
        assert_eq!(plan[0], ("保存(S)".to_string(), MessageAnswer::Custom(501)));
        assert_eq!(plan[1].1, MessageAnswer::Custom(502));
        assert_eq!(default_button_index(&custom, plan.len()), 0);
        assert_eq!(
            default_button_index(
                &MessageDialog::new("x").default_button(MessageDefault::Third),
                2
            ),
            1,
            "an out-of-range default clamps to the last button"
        );
    }

    #[test]
    fn dialog_results_arrive_through_the_queue() {
        let (read, write) = UnixStream::pair().expect("pipe");
        read.set_nonblocking(true).expect("nonblocking");
        write.set_nonblocking(true).expect("nonblocking");
        let queue = DialogQueue::new(write);
        let worker = queue.worker().expect("worker");
        worker.post(DialogDone {
            id: DialogId(3),
            modal: true,
            result: DialogResult::Message(Some(MessageAnswer::Yes)),
        });
        let mut buffer = [0u8; 8];
        use std::io::Read;
        let mut read = read;
        assert!(read.read(&mut buffer).unwrap_or(0) > 0, "the pipe woke");
        let done = queue.drain();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, DialogId(3));
        assert!(done[0].modal);
        assert_eq!(
            done[0].result,
            DialogResult::Message(Some(MessageAnswer::Yes))
        );
        assert!(queue.drain().is_empty());
    }

    #[derive(Clone, Default)]
    struct MockPortal {
        calls: Arc<Mutex<Vec<(String, String, String, bool, bool)>>>,
        ready: Option<mpsc::Sender<()>>,
    }

    #[interface(name = "org.freedesktop.portal.FileChooser")]
    impl MockPortal {
        #[zbus(name = "OpenFile")]
        fn open_file(
            &self,
            parent: String,
            title: String,
            options: HashMap<String, OwnedValue>,
        ) -> OwnedObjectPath {
            self.record(&parent, &title, &options, true);
            OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/request/x/y")
                .expect("handle")
        }

        #[zbus(name = "SaveFile")]
        fn save_file(
            &self,
            parent: String,
            title: String,
            options: HashMap<String, OwnedValue>,
        ) -> OwnedObjectPath {
            self.record(&parent, &title, &options, false);
            OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/request/x/y")
                .expect("handle")
        }
    }

    impl MockPortal {
        fn record(
            &self,
            parent: &str,
            title: &str,
            options: &HashMap<String, OwnedValue>,
            open: bool,
        ) {
            let token = options
                .get("handle_token")
                .and_then(|value| value.downcast_ref::<String>().ok())
                .unwrap_or_default();
            let multiple = options
                .get("multiple")
                .and_then(|value| value.downcast_ref::<bool>().ok())
                .unwrap_or(false);
            if let Ok(mut calls) = self.calls.lock() {
                calls.push((parent.to_string(), title.to_string(), token, multiple, open));
            }
            if let Some(ready) = &self.ready {
                let _ = ready.send(());
            }
        }
    }

    /// A full portal round trip: the client subscribes, calls `OpenFile`, the
    /// mock acknowledges and the test emits the `Response` signal the client
    /// is waiting for. Skips when the session bus is missing or a real portal
    /// owns the name.
    #[test]
    fn portal_file_round_trip_decodes_uris() {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let (ready, called) = mpsc::channel();
        let mock = MockPortal {
            ready: Some(ready),
            ..Default::default()
        };
        let calls = mock.calls.clone();
        let server = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.name(PORTAL_SERVICE))
            .and_then(|builder| builder.serve_at(PORTAL_PATH, mock))
            .and_then(|builder| builder.build());
        let Ok(_server) = server else {
            return;
        };

        let connection = Connection::session().expect("client");
        let unique = connection.unique_name().expect("unique").to_string();
        let dialog = FileDialog::open()
            .title("打开")
            .multi_select(true)
            .filter("音频", "*.mp3");
        #[cfg(feature = "wayland")]
        let parent = DialogParent::Wayland("7".to_string());
        #[cfg(not(feature = "wayland"))]
        let parent = DialogParent::Raw(7);
        let client = std::thread::spawn(move || {
            portal_file_on(&connection, &dialog, Some(&parent), true)
        });
        called
            .recv_timeout(Duration::from_secs(5))
            .expect("portal call");
        let (parent, title, token, multiple, open) = {
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            calls[0].clone()
        };
        #[cfg(feature = "wayland")]
        assert_eq!(parent, "wayland:7");
        #[cfg(not(feature = "wayland"))]
        assert_eq!(parent, "x11:7");
        assert_eq!(title, "打开");
        assert!(multiple && open);
        let path = request_path(&unique, &token);

        // Answer like the portal: response 0 with the chosen URIs.
        let signal = Connection::session().expect("signal sender");
        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        results.insert(
            "uris".to_string(),
            OwnedValue::try_from(Value::from(vec![
                "file:///home/u/Music/a%20b.mp3".to_string(),
                "file:///home/u/Music/c.mp3".to_string(),
            ]))
            .unwrap(),
        );
        signal
            .emit_signal(
                None::<&str>,
                path.as_str(),
                REQUEST_INTERFACE,
                "Response",
                &(0u32, results),
            )
            .expect("emit Response");

        let paths = client.join().expect("client thread");
        assert_eq!(
            paths,
            Some(vec![
                "/home/u/Music/a b.mp3".to_string(),
                "/home/u/Music/c.mp3".to_string()
            ])
        );
    }
}
