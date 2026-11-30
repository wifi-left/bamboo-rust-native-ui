// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Self-painted X11 popup menus (D161).
//!
//! [`crate::menu::Menu`] is laid out with the theme's body font and painted
//! with the software canvas into an override-redirect window. Submenus are
//! separate popup windows placed beside their parent panel; one pointer grab
//! and one keyboard grab on the root popup own the interaction. The pixels,
//! the font and the colors are the application's theme, which is why the menu
//! is painted rather than handed to a toolkit (the Linux plan is GTK-free).
//!
//! The host runs [`show`] from its event loop, never from a `Host` callback:
//! the function runs a modal loop, and dispatching that while the application
//! host is borrowed would re-enter the window state. The selection comes back
//! synchronously as the item's command id.

use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Gcontext, GrabMode, GrabStatus,
    ImageFormat, KeyButMask, PropMode, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use crate::backend::linux::software::{SoftwareCanvas, SoftwareResources};
use crate::backend::{Canvas, ImageData, ImageId, TextAlign};
use crate::geometry::{Point, Rect, Size};
use crate::menu::{Menu, MenuEntry, MenuSource};
use crate::painter::Painter;
use crate::WidgetId;

use super::KeyMap;

const PAD_X: f32 = 10.0;
const PAD_Y: f32 = 5.0;
const CHECK_W: f32 = 18.0;
const SHORTCUT_GAP: f32 = 24.0;
const SUBMENU_W: f32 = 14.0;
const ROW_MIN_H: f32 = 22.0;
const ROW_PAD_Y: f32 = 5.0;
const SEPARATOR_H: f32 = 9.0;
const HIGHLIGHT_INSET: f32 = 2.0;
const PANEL_OVERLAP: i32 = 2;
/// Free space kept above and below a scrolled panel inside the work area.
const VIEWPORT_EDGE: i32 = 4;
/// Height of the scroll-indicator band at a truncated panel's top/bottom.
const ARROW_BAND: f32 = 13.0;

/// A menu the application asked to open. Anchors are client DIPs; the host
/// converts them to screen pixels when the popup opens.
pub(crate) struct MenuRequest {
    pub widget: WidgetId,
    pub menu: Menu,
    pub anchor: Point,
    /// Control rectangle the popup must not cover (it flips above it).
    pub avoid: Option<Rect>,
    pub source: MenuSource,
}

/// One laid-out row: `entry` indexes the menu's full entry list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Row {
    pub entry: usize,
    pub rect: Rect,
}

/// A measured panel: its DIP size, its visible rows and the text columns.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PanelLayout {
    pub size: Size,
    pub rows: Vec<Row>,
    label_x: f32,
    shortcut_left: f32,
    shortcut_right: f32,
    arrow_x: f32,
}

/// Text without the `&` mnemonic marker (`&&` becomes one `&`).
pub(crate) fn display_label(label: &str) -> String {
    let mut text = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            if chars.peek() == Some(&'&') {
                chars.next();
                text.push('&');
            }
            continue;
        }
        text.push(ch);
    }
    text
}

/// The access key a label declares (`"&File"` → `F`).
pub(crate) fn mnemonic(label: &str) -> Option<char> {
    let mut chars = label.chars();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            return match chars.next() {
                Some('&') => None,
                other => other,
            };
        }
    }
    None
}

/// Keep the entries the popup shows: no leading/trailing separator and no
/// doubled separator (the same rule the Windows builder applies).
fn visible_entries(menu: &Menu) -> Vec<usize> {
    let entries = menu.entries();
    let mut visible = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let separator = matches!(entry, MenuEntry::Separator);
        if separator {
            let previous_separator = visible
                .last()
                .map(|last| matches!(entries[*last], MenuEntry::Separator))
                .unwrap_or(true);
            if previous_separator || index + 1 == entries.len() {
                continue;
            }
        }
        visible.push(index);
    }
    visible
}

/// Measure and lay out one panel with the theme's body font.
pub(crate) fn layout_panel(
    menu: &Menu,
    canvas: &mut dyn Canvas,
    painter: &Painter,
) -> PanelLayout {
    let entries = menu.entries();
    let visible = visible_entries(menu);
    let body = painter.body().clone();
    let small = painter.small().clone();
    let line = canvas
        .measure_text("Xg", &body)
        .height
        .max(ROW_MIN_H - ROW_PAD_Y * 2.0);
    let row_h = (line + ROW_PAD_Y * 2.0).max(ROW_MIN_H);

    let mut label_w: f32 = 0.0;
    let mut shortcut_w: f32 = 0.0;
    let mut has_shortcut = false;
    let mut has_submenu = false;
    for index in &visible {
        match &entries[*index] {
            MenuEntry::Item(item) => {
                let text = display_label(item.label());
                label_w = label_w.max(canvas.measure_text(&text, &body).width);
                if let Some(shortcut) = item.shortcut_text() {
                    has_shortcut = true;
                    shortcut_w = shortcut_w.max(canvas.measure_text(shortcut, &small).width);
                }
            }
            MenuEntry::Submenu(submenu) => {
                let text = display_label(submenu.label());
                label_w = label_w.max(canvas.measure_text(&text, &body).width);
                has_submenu = true;
            }
            MenuEntry::Separator => {}
        }
    }
    let label_x = PAD_X + CHECK_W;
    let label_right = label_x + label_w;
    let shortcut_right = label_right + if has_shortcut { SHORTCUT_GAP + shortcut_w } else { 0.0 };
    let width = shortcut_right + if has_submenu { SUBMENU_W } else { 0.0 } + PAD_X;
    let width = width.max(120.0);

    let mut rows = Vec::with_capacity(visible.len());
    let mut y = PAD_Y;
    for index in visible {
        let height = if matches!(entries[index], MenuEntry::Separator) {
            SEPARATOR_H
        } else {
            row_h
        };
        rows.push(Row {
            entry: index,
            rect: Rect::new(HIGHLIGHT_INSET, y, width - HIGHLIGHT_INSET, y + height),
        });
        y += height;
    }
    PanelLayout {
        size: Size::new(width, y + PAD_Y),
        rows,
        label_x,
        shortcut_left: shortcut_right - shortcut_w,
        shortcut_right: shortcut_right.max(label_right),
        arrow_x: width - PAD_X - SUBMENU_W,
    }
}

/// The row under a panel-relative DIP point, separators included.
fn row_at(layout: &PanelLayout, point: Point) -> Option<usize> {
    layout
        .rows
        .iter()
        .position(|row| row.rect.contains_point(point))
}

/// Prefix typed while a menu is open; the buffer expires after 700 ms.
#[derive(Default)]
struct TypeAhead {
    text: String,
    at: Option<Instant>,
}

impl TypeAhead {
    fn push(&mut self, ch: char) -> &str {
        let now = Instant::now();
        match self.at {
            Some(at) if now.duration_since(at) < Duration::from_millis(700) => self.text.push(ch),
            _ => {
                self.text.clear();
                self.text.push(ch);
            }
        }
        self.at = Some(now);
        &self.text
    }

    fn reset(&mut self) {
        self.text.clear();
        self.at = None;
    }
}

/// The next enabled row whose visible label starts with `text` (case
/// insensitive), cycling forward from `from`.
fn type_ahead(
    menu: &Menu,
    layout: &PanelLayout,
    from: Option<usize>,
    text: &str,
) -> Option<usize> {
    let needle = text.to_lowercase();
    if needle.is_empty() || layout.rows.is_empty() {
        return None;
    }
    let count = layout.rows.len();
    let start = from.map(|row| row + 1).unwrap_or(0);
    for step in 0..count {
        let row = (start + step) % count;
        if !enabled_row(menu, layout, row) {
            continue;
        }
        let label = match &menu.entries()[layout.rows[row].entry] {
            MenuEntry::Item(item) => item.label(),
            MenuEntry::Submenu(submenu) => submenu.label(),
            MenuEntry::Separator => continue,
        };
        if display_label(label).to_lowercase().starts_with(&needle) {
            return Some(row);
        }
    }
    // A single character also matches the item's `&` access key, the way
    // pressing an access key in a native menu moves to its item.
    let mut wanted = needle.chars();
    if wanted.next().is_none() || wanted.next().is_some() {
        return None;
    }
    let access = needle.chars().next()?;
    for step in 0..count {
        let row = (start + step) % count;
        if !enabled_row(menu, layout, row) {
            continue;
        }
        let label = match &menu.entries()[layout.rows[row].entry] {
            MenuEntry::Item(item) => item.label(),
            MenuEntry::Submenu(submenu) => submenu.label(),
            MenuEntry::Separator => continue,
        };
        if mnemonic(label).map(|key| key.to_ascii_lowercase()) == Some(access) {
            return Some(row);
        }
    }
    None
}

/// The scroll offset that makes `row_top..row_bottom` visible inside a
/// `viewport` scrolled by `scroll` (unchanged when it already is).
fn scroll_target(row_top: f32, row_bottom: f32, scroll: f32, viewport: f32) -> f32 {
    if row_top < scroll {
        row_top
    } else if row_bottom > scroll + viewport {
        row_bottom - viewport
    } else {
        scroll
    }
}

/// The first row a keyboard or a freshly opened submenu can highlight: skip
/// separators and disabled entries.
fn first_enabled_row(menu: &Menu, layout: &PanelLayout) -> Option<usize> {
    layout
        .rows
        .iter()
        .enumerate()
        .find_map(|(row, _)| enabled_row(menu, layout, row).then_some(row))
}

fn row_is_separator(menu: &Menu, layout: &PanelLayout, row: usize) -> bool {
    matches!(menu.entries()[layout.rows[row].entry], MenuEntry::Separator)
}

/// Whether the row at `row` can be highlighted and activated.
fn enabled_row(menu: &Menu, layout: &PanelLayout, row: usize) -> bool {
    match &menu.entries()[layout.rows[row].entry] {
        MenuEntry::Item(item) => !item.is_disabled(),
        MenuEntry::Submenu(submenu) => !submenu.is_disabled(),
        MenuEntry::Separator => false,
    }
}

/// Move the highlight by `step`, wrapping at the ends, skipping separators and
/// disabled rows.
fn move_highlight(
    menu: &Menu,
    layout: &PanelLayout,
    from: Option<usize>,
    step: i32,
) -> Option<usize> {
    let count = layout.rows.len();
    if count == 0 {
        return None;
    }
    let start = from.unwrap_or(if step >= 0 { count - 1 } else { 0 });
    let mut index = start as i32;
    for _ in 0..count {
        index = (index + step).rem_euclid(count as i32);
        let row = index as usize;
        if enabled_row(menu, layout, row) {
            return Some(row);
        }
    }
    None
}

/// First/last enabled row for Home/End.
fn edge_row(menu: &Menu, layout: &PanelLayout, last: bool) -> Option<usize> {
    let mut rows = layout
        .rows
        .iter()
        .enumerate()
        .filter(|(row, _)| enabled_row(menu, layout, *row))
        .map(|(row, _)| row);
    if last {
        rows.next_back()
    } else {
        rows.next()
    }
}

/// The menu a `path` of submenu entry indices selects from `root`.
fn menu_at<'a>(root: &'a Menu, path: &[usize]) -> Option<&'a Menu> {
    let mut menu = root;
    for index in path {
        match menu.entries().get(*index) {
            Some(MenuEntry::Submenu(submenu)) => menu = &submenu.menu,
            _ => return None,
        }
    }
    Some(menu)
}

/// Where the root popup goes: the anchor, flipped above `avoid` when it would
/// overflow, and clamped inside `bounds` (screen pixels).
pub(crate) fn place_root(
    anchor: (i32, i32),
    size: (i32, i32),
    avoid: Option<(i32, i32, i32, i32)>,
    bounds: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (bx, by, bw, bh) = bounds;
    let right = bx + bw;
    let bottom = by + bh;
    let mut x = anchor.0;
    let mut y = anchor.1;
    if let Some((ax, ay, _, _)) = avoid {
        let overflows_bottom = anchor.1 + size.1 > bottom;
        let fits_above = ay - size.1 >= by;
        if overflows_bottom && fits_above {
            x = ax;
            y = ay - 2 - size.1;
        }
    }
    x = x.clamp(bx, (right - size.0).max(bx));
    y = y.clamp(by, (bottom - size.1).max(by));
    (x, y)
}

/// Where a submenu goes: beside its parent panel, flipped left at the screen
/// edge and clamped vertically.
pub(crate) fn place_submenu(
    parent: (i32, i32, i32, i32),
    row_top: i32,
    size: (i32, i32),
    bounds: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (px, _, pw, _) = parent;
    let (bx, by, bw, bh) = bounds;
    let right = bx + bw;
    let bottom = by + bh;
    let mut x = px + pw - PANEL_OVERLAP;
    if x + size.0 > right {
        x = px - size.0 + PANEL_OVERLAP;
    }
    x = x.clamp(bx, (right - size.0).max(bx));
    let y = (row_top - 4).clamp(by, (bottom - size.1).max(by));
    (x, y)
}

/// Read `_NET_WORKAREA` (the current desktop's rectangle); the screen size
/// when the window manager does not publish one.
pub(crate) fn work_area(conn: &RustConnection, root: Window) -> (i32, i32, i32, i32) {
    let (screen_w, screen_h) = conn
        .get_geometry(root)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|geometry| (geometry.width as i32, geometry.height as i32))
        .unwrap_or((1280, 1024));
    let atom = |name: &[u8]| -> Option<u32> {
        conn.intern_atom(false, name)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.atom)
    };
    let Some(work) = atom(b"_NET_WORKAREA") else {
        return (0, 0, screen_w, screen_h);
    };
    let desktop = atom(b"_NET_CURRENT_DESKTOP").and_then(|property| {
        conn.get_property(false, root, property, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32().and_then(|mut values| values.next()))
    });
    let Some(reply) = conn
        .get_property(false, root, work, AtomEnum::CARDINAL, 0, 64)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    else {
        return (0, 0, screen_w, screen_h);
    };
    let values: Vec<u32> = reply
        .value32()
        .map(|values| values.collect())
        .unwrap_or_default();
    let offset = desktop.unwrap_or(0) as usize * 4;
    match values.get(offset..offset + 4) {
        Some(&[x, y, w, h]) if w > 0 && h > 0 => (x as i32, y as i32, w as i32, h as i32),
        _ => (0, 0, screen_w, screen_h),
    }
}

/// The owner window's client origin in root coordinates.
fn client_origin(conn: &RustConnection, owner: Window, root: Window) -> (i32, i32) {
    conn.translate_coordinates(owner, root, 0, 0)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| (reply.dst_x as i32, reply.dst_y as i32))
        .unwrap_or((0, 0))
}

fn pixels(dips: f32, scale: f32) -> i32 {
    (dips * scale).round().max(1.0) as i32
}

/// An icon cache key: the pixels plus their size.
fn icon_id(icon: &crate::menu::MenuIcon) -> ImageId {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in icon.rgba() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash ^= (icon.width() as u64) << 32 | icon.height() as u64;
    ImageId(hash)
}

/// Paint one panel; `highlighted` is a row index into `layout.rows`.
pub(crate) fn paint_panel(
    canvas: &mut dyn Canvas,
    painter: &Painter,
    menu: &Menu,
    layout: &PanelLayout,
    highlighted: Option<usize>,
    scroll: f32,
    viewport: f32,
) {
    let palette = painter.palette();
    let full = Rect::from_xywh(0.0, 0.0, layout.size.width, viewport);
    canvas.fill_rect(full, palette.card);
    // A one-DIP border keeps the panel readable over any page content.
    canvas.fill_rect(Rect::new(0.0, 0.0, full.right, 1.0), palette.divider);
    canvas.fill_rect(
        Rect::new(0.0, full.bottom - 1.0, full.right, full.bottom),
        palette.divider,
    );
    canvas.fill_rect(Rect::new(0.0, 0.0, 1.0, full.bottom), palette.divider);
    canvas.fill_rect(
        Rect::new(full.right - 1.0, 0.0, full.right, full.bottom),
        palette.divider,
    );

    for (row_index, _) in layout.rows.iter().enumerate() {
        paint_row(
            canvas,
            painter,
            menu,
            layout,
            row_index,
            highlighted,
            scroll,
            viewport,
        );
    }
    // A menu taller than the work area scrolls: show which direction has
    // more content (the wheel and the keyboard both scroll).
    let body = painter.body().clone();
    let scroll_max = (layout.size.height - viewport).max(0.0);
    if scroll > 0.5 {
        let band = Rect::new(0.0, 1.0, full.right, ARROW_BAND);
        canvas.fill_rect(band, palette.card);
        canvas.text(band, "▴", &body, TextAlign::Center, palette.muted);
    }
    if scroll < scroll_max - 0.5 {
        let band = Rect::new(0.0, full.bottom - ARROW_BAND, full.right, full.bottom - 1.0);
        canvas.fill_rect(band, palette.card);
        canvas.text(band, "▾", &body, TextAlign::Center, palette.muted);
    }
}

/// Paint one row band (its background and content) over the card fill.
///
/// Highlight changes repaint only the old and new bands, so this must fully
/// cover the band: the card color first, then the row's hover state and text.
pub(crate) fn paint_row(
    canvas: &mut dyn Canvas,
    painter: &Painter,
    menu: &Menu,
    layout: &PanelLayout,
    row_index: usize,
    highlighted: Option<usize>,
    scroll: f32,
    viewport: f32,
) {
    let palette = painter.palette();
    let body = painter.body().clone();
    let small = painter.small().clone();
    let width = layout.size.width;
    let Some(row) = layout.rows.get(row_index) else {
        return;
    };
    let rect = Rect::new(
        row.rect.left,
        row.rect.top - scroll,
        row.rect.right,
        row.rect.bottom - scroll,
    );
    if rect.bottom <= 0.0 || rect.top >= viewport {
        return;
    }
    let entry = &menu.entries()[row.entry];
    canvas.fill_rect(rect, palette.card);
    if matches!(entry, MenuEntry::Separator) {
        let y = (rect.top + rect.bottom) / 2.0;
        canvas.fill_rect(
            Rect::new(PAD_X, y, width - PAD_X, y + 1.0),
            palette.divider,
        );
        return;
    }
    if highlighted == Some(row_index) {
        canvas.fill_rect(rect, palette.row_hover);
    }
    let text_color = match entry {
        MenuEntry::Item(item) if item.is_disabled() => palette.text_disabled,
        MenuEntry::Submenu(submenu) if submenu.is_disabled() => palette.text_disabled,
        _ => palette.text,
    };
    let (label, checked, icon, shortcut, arrow) = match entry {
        MenuEntry::Item(item) => (
            item.label(),
            item.is_checked(),
            item.icon_image(),
            item.shortcut_text(),
            false,
        ),
        MenuEntry::Submenu(submenu) => (submenu.label(), false, None, None, true),
        MenuEntry::Separator => return,
    };
    if checked {
        canvas.text(
            Rect::new(PAD_X, rect.top, PAD_X + CHECK_W, rect.bottom),
            "✓",
            &body,
            TextAlign::Center,
            palette.muted,
        );
    }
    if let Some(icon) = icon {
        let side = (rect.height() - 8.0).clamp(8.0, 18.0);
        let x = PAD_X + (CHECK_W - side) / 2.0;
        let y = rect.top + (rect.height() - side) / 2.0;
        canvas.image(
            Rect::from_xywh(x, y, side, side),
            false,
            icon_id(icon),
            ImageData {
                rgba: icon.rgba(),
                width: icon.width() as u32,
                height: icon.height() as u32,
            },
        );
    }
    let label_right = if arrow {
        layout.arrow_x - 4.0
    } else if shortcut.is_some() {
        layout.shortcut_left - 8.0
    } else {
        width - PAD_X
    };
    canvas.text(
        Rect::new(layout.label_x, rect.top, label_right, rect.bottom),
        &display_label(label),
        &body,
        TextAlign::Left,
        text_color,
    );
    if let Some(shortcut) = shortcut {
        canvas.text(
            Rect::new(
                layout.shortcut_left,
                rect.top,
                layout.shortcut_right,
                rect.bottom,
            ),
            shortcut,
            &small,
            TextAlign::Right,
            palette.muted,
        );
    }
    if arrow {
        canvas.text(
            Rect::new(
                layout.arrow_x,
                rect.top,
                width - PAD_X + 6.0,
                rect.bottom,
            ),
            "▸",
            &body,
            TextAlign::Center,
            palette.muted,
        );
    }
}

struct PopupAtoms {
    window_type: u32,
    popup_menu: u32,
}

fn popup_atoms(conn: &RustConnection) -> Option<PopupAtoms> {
    let intern = |name: &[u8]| -> Option<u32> {
        conn.intern_atom(false, name)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.atom)
    };
    Some(PopupAtoms {
        window_type: intern(b"_NET_WM_WINDOW_TYPE")?,
        popup_menu: intern(b"_NET_WM_WINDOW_TYPE_POPUP_MENU")?,
    })
}

struct Popup {
    window: Window,
    buffer: Vec<u8>,
    px_w: u16,
    px_h: u16,
    origin: (i32, i32),
    layout: PanelLayout,
    /// Entry indices from the root menu to this panel's menu.
    path: Vec<usize>,
    highlighted: Option<usize>,
    /// Visible height in DIPs; a menu taller than the work area scrolls.
    viewport: f32,
    /// Scroll offset in DIPs (0 when the whole menu fits).
    scroll: f32,
}

impl Popup {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.origin.0
            && y >= self.origin.1
            && x < self.origin.0 + self.px_w as i32
            && y < self.origin.1 + self.px_h as i32
    }

    fn local(&self, x: i32, y: i32, scale: f32) -> Point {
        Point::new(
            (x - self.origin.0) as f32 / scale,
            (y - self.origin.1) as f32 / scale,
        )
    }

    /// The largest scroll offset (0 when the menu fits).
    fn scroll_max(&self) -> f32 {
        (self.layout.size.height - self.viewport).max(0.0)
    }

    /// A point in the panel's window mapped into the unscrolled layout.
    fn layout_point(&self, x: i32, y: i32, scale: f32) -> Point {
        let local = self.local(x, y, scale);
        Point::new(local.x, local.y + self.scroll)
    }
}

/// The tallest viewport the work area allows, in DIPs.
fn max_viewport(bounds: (i32, i32, i32, i32), scale: f32) -> f32 {
    ((bounds.3 - VIEWPORT_EDGE * 2).max(ROW_MIN_H as i32) as f32) / scale
}

/// What a key press does to the popup.
enum Outcome {
    Continue,
    Close(Option<u32>),
}

struct Scene<'a> {
    conn: &'a RustConnection,
    root: Window,
    gc: Gcontext,
    depth: u8,
    visual: u32,
    scale: f32,
    dpi: f32,
    keymap: &'a KeyMap,
    painter: &'a Painter,
    resources: &'a mut SoftwareResources,
    root_menu: &'a Menu,
    bounds: (i32, i32, i32, i32),
    atoms: PopupAtoms,
    popups: Vec<Popup>,
}

impl<'a> Scene<'a> {
    fn panel_menu(&self, index: usize) -> Option<&'a Menu> {
        let path = &self.popups.get(index)?.path;
        menu_at(self.root_menu, path)
    }

    fn repaint(&mut self, index: usize) {
        let Some(popup) = self.popups.get_mut(index) else {
            return;
        };
        let Some(menu) = menu_at(self.root_menu, &popup.path) else {
            return;
        };
        let mut buffer = std::mem::take(&mut popup.buffer);
        {
            let mut canvas = SoftwareCanvas::new(
                &mut buffer,
                popup.px_w as usize,
                popup.px_h as usize,
                self.scale,
                self.dpi,
                self.resources,
            );
            paint_panel(
                &mut canvas,
                self.painter,
                menu,
                &popup.layout,
                popup.highlighted,
                popup.scroll,
                popup.viewport,
            );
        }
        let popup = &mut self.popups[index];
        let _ = self.conn.put_image(
            ImageFormat::Z_PIXMAP,
            popup.window,
            self.gc,
            popup.px_w,
            popup.px_h,
            0,
            0,
            0,
            self.depth,
            &buffer,
        );
        popup.buffer = buffer;
        let _ = self.conn.flush();
    }

    fn measure(&mut self, menu: &Menu) -> PanelLayout {
        let mut scratch = [0u8; 4];
        let mut canvas =
            SoftwareCanvas::new(&mut scratch, 1, 1, self.scale, self.dpi, self.resources);
        layout_panel(menu, &mut canvas, self.painter)
    }

    fn create_panel(
        &mut self,
        path: Vec<usize>,
        origin: (i32, i32),
        layout: PanelLayout,
    ) -> Option<usize> {
        let window = self.conn.generate_id().ok()?;
        let viewport = layout.size.height.min(max_viewport(self.bounds, self.scale));
        let px_w = pixels(layout.size.width, self.scale).clamp(1, u16::MAX as i32) as u16;
        let px_h = pixels(viewport, self.scale).clamp(1, u16::MAX as i32) as u16;
        let background = self.painter.palette().card;
        let pixel =
            (background.r as u32) << 16 | (background.g as u32) << 8 | background.b as u32;
        let mask = EventMask::EXPOSURE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION
            | EventMask::BUTTON1_MOTION
            | EventMask::BUTTON2_MOTION
            | EventMask::BUTTON3_MOTION
            | EventMask::ENTER_WINDOW
            | EventMask::LEAVE_WINDOW;
        self.conn
            .create_window(
                self.depth,
                window,
                self.root,
                origin.0.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
                origin.1.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
                px_w,
                px_h,
                0,
                WindowClass::INPUT_OUTPUT,
                self.visual,
                &CreateWindowAux {
                    override_redirect: Some(1),
                    event_mask: Some(mask),
                    background_pixel: Some(pixel),
                    border_pixel: Some(pixel),
                    ..Default::default()
                },
            )
            .ok()?;
        let _ = self.conn.change_property32(
            PropMode::REPLACE,
            window,
            self.atoms.window_type,
            AtomEnum::ATOM,
            &[self.atoms.popup_menu],
        );
        let index = self.popups.len();
        self.popups.push(Popup {
            window,
            buffer: vec![0u8; px_w as usize * px_h as usize * 4],
            px_w,
            px_h,
            origin,
            layout,
            path,
            highlighted: None,
            viewport,
            scroll: 0.0,
        });
        let menu = self.panel_menu(index)?;
        if let Some(row) = first_enabled_row(menu, &self.popups[index].layout) {
            self.popups[index].highlighted = Some(row);
        }
        self.repaint(index);
        let _ = self.conn.map_window(window);
        let _ = self.conn.flush();
        Some(index)
    }

    fn close_below(&mut self, depth: usize) {
        while self.popups.len() > depth + 1 {
            let popup = self.popups.pop().expect("checked length");
            let _ = self.conn.destroy_window(popup.window);
        }
    }

    fn highlight(&mut self, panel: usize, row: Option<usize>) {
        let Some(popup) = self.popups.get_mut(panel) else {
            return;
        };
        let old = popup.highlighted;
        if old == row {
            return;
        }
        popup.highlighted = row;
        // A keyboard/type-ahead move can land outside the viewport: scroll it
        // in and repaint the whole panel instead of two bands.
        if let Some(row) = row
            && self.ensure_visible(panel, row)
        {
            self.repaint(panel);
            return;
        }
        // Only the old and the new band change: repainting the whole panel (and
        // re-uploading it) on every hover is wasted work.
        let mut rows = Vec::with_capacity(2);
        if let Some(old) = old {
            rows.push(old);
        }
        if let Some(row) = row {
            rows.push(row);
        }
        self.repaint_rows(panel, &rows);
    }

    /// Scroll `panel` the least distance that shows `row`; true when it moved.
    fn ensure_visible(&mut self, panel: usize, row: usize) -> bool {
        let Some(popup) = self.popups.get_mut(panel) else {
            return false;
        };
        let Some(entry) = popup.layout.rows.get(row) else {
            return false;
        };
        let scroll = scroll_target(
            entry.rect.top,
            entry.rect.bottom,
            popup.scroll,
            popup.viewport,
        )
        .clamp(0.0, popup.scroll_max());
        let changed = (scroll - popup.scroll).abs() > 0.5;
        popup.scroll = scroll;
        changed
    }

    /// Wheel over a panel: `notches` positive scrolls down.
    fn scroll_by(&mut self, panel: usize, notches: f32) {
        let Some(popup) = self.popups.get_mut(panel) else {
            return;
        };
        let step = popup
            .layout
            .rows
            .first()
            .map(|row| row.rect.height())
            .unwrap_or(ROW_MIN_H)
            * 3.0;
        let max = popup.scroll_max();
        let next = (popup.scroll + notches * step).clamp(0.0, max);
        if (next - popup.scroll).abs() < 0.5 {
            return;
        }
        popup.scroll = next;
        self.repaint(panel);
    }

    /// Repaint and re-upload only the given row bands of a panel.
    fn repaint_rows(&mut self, index: usize, rows: &[usize]) {
        if rows.is_empty() {
            return;
        }
        let Some(popup) = self.popups.get_mut(index) else {
            return;
        };
        let Some(menu) = menu_at(self.root_menu, &popup.path) else {
            return;
        };
        let mut buffer = std::mem::take(&mut popup.buffer);
        let mut bands: Vec<(i16, i16, u16, u16)> = Vec::with_capacity(rows.len());
        {
            let mut canvas = SoftwareCanvas::new(
                &mut buffer,
                popup.px_w as usize,
                popup.px_h as usize,
                self.scale,
                self.dpi,
                self.resources,
            );
            for &row in rows {
                let Some(rect) = popup.layout.rows.get(row).map(|row| row.rect) else {
                    continue;
                };
                paint_row(
                    &mut canvas,
                    self.painter,
                    menu,
                    &popup.layout,
                    row,
                    popup.highlighted,
                    popup.scroll,
                    popup.viewport,
                );
                let px = Rect::new(
                    rect.left,
                    rect.top - popup.scroll,
                    rect.right,
                    rect.bottom - popup.scroll,
                )
                .to_px(self.scale);
                let top = px.top.clamp(0, popup.px_h as i32) as i16;
                let bottom = px.bottom.clamp(0, popup.px_h as i32) as i16;
                if bottom > top {
                    bands.push((0, top, popup.px_w, (bottom - top) as u16));
                }
            }
        }
        for (x, y, w, h) in bands {
            // `put_image` reads the pixels from the start of the slice: a row
            // band must upload *its own* rows, not the top of the buffer.
            let data = band_slice(&buffer, popup.px_w, y, h);
            let _ = self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                popup.window,
                self.gc,
                w,
                h,
                x,
                y,
                0,
                self.depth,
                data,
            );
        }
        popup.buffer = buffer;
        let _ = self.conn.flush();
    }

    /// Open (or reuse) the submenu of a row of `panel`.
    fn open_submenu(&mut self, panel: usize, row: usize) {
        let Some(menu) = self.panel_menu(panel) else {
            return;
        };
        let Some(entry) = self.popups[panel].layout.rows.get(row) else {
            return;
        };
        let MenuEntry::Submenu(submenu) = &menu.entries()[entry.entry] else {
            return;
        };
        if submenu.is_disabled() || submenu.menu.is_empty() {
            return;
        }
        let mut path = self.popups[panel].path.clone();
        path.push(entry.entry);
        if self.popups.len() > panel + 1 && self.popups[panel + 1].path == path {
            return;
        }
        self.close_below(panel);
        let Some(submenu_menu) = menu_at(self.root_menu, &path) else {
            return;
        };
        let layout = self.measure(submenu_menu);
        let viewport = layout.size.height.min(max_viewport(self.bounds, self.scale));
        let size = (pixels(layout.size.width, self.scale), pixels(viewport, self.scale));
        let (parent_origin, parent_w, parent_h, row_top) = {
            let parent = &self.popups[panel];
            (
                parent.origin,
                parent.px_w as i32,
                parent.px_h as i32,
                parent.origin.1
                    + ((parent.layout.rows[row].rect.top - parent.scroll) * self.scale).round()
                        as i32,
            )
        };
        let origin = place_submenu(
            (parent_origin.0, parent_origin.1, parent_w, parent_h),
            row_top,
            size,
            self.bounds,
        );
        self.create_panel(path, origin, layout);
    }

    fn hover(&mut self, x: i32, y: i32) {
        let mut target = None;
        for (index, popup) in self.popups.iter().enumerate() {
            if popup.contains(x, y) {
                let point = popup.layout_point(x, y, self.scale);
                target = Some((index, row_at(&popup.layout, point)));
            }
        }
        let Some((panel, row)) = target else {
            self.close_below(0);
            self.highlight(0, None);
            return;
        };
        let Some(menu) = self.panel_menu(panel) else {
            return;
        };
        let Some(row) = row else {
            self.close_below(panel);
            self.highlight(panel, None);
            return;
        };
        if row_is_separator(menu, &self.popups[panel].layout, row) {
            self.close_below(panel);
            self.highlight(panel, None);
            return;
        }
        // Moving within the row that owns the open submenu (or across the
        // panel padding) must not destroy and recreate it: only a different
        // row replaces the open chain.
        let parent_entry = self.popups[panel].layout.rows[row].entry;
        let keeps_submenu = self
            .popups
            .get(panel + 1)
            .map(|submenu| submenu.path.last().copied() == Some(parent_entry))
            .unwrap_or(false);
        if !keeps_submenu {
            self.close_below(panel);
        }
        self.highlight(panel, Some(row));
        if !keeps_submenu {
            self.open_submenu(panel, row);
        }
    }

    /// Run a row: an item selects, a submenu opens.
    fn activate(&mut self, panel: usize, row: usize) -> Option<u32> {
        let menu = self.panel_menu(panel)?;
        let entry = self.popups[panel].layout.rows.get(row)?;
        match &menu.entries()[entry.entry] {
            MenuEntry::Item(item) if !item.is_disabled() => Some(item.command()),
            MenuEntry::Submenu(submenu) if !submenu.is_disabled() => {
                self.open_submenu(panel, row);
                None
            }
            _ => None,
        }
    }

    fn key(&mut self, keycode: u8, state: KeyButMask, typing: &mut TypeAhead) -> Outcome {
        let shift = state.contains(KeyButMask::SHIFT);
        let caps = state.contains(KeyButMask::LOCK);
        let keysym = self.keymap.keysym(keycode, shift, caps);
        let depth = self.popups.len().saturating_sub(1);
        let Some(menu) = self.panel_menu(depth) else {
            return Outcome::Close(None);
        };
        // Navigation keys end a typed prefix; printable keys extend it.
        if matches!(
            keysym,
            0xff1b | 0xff52 | 0xff54 | 0xff50 | 0xff57 | 0xff51 | 0xff53 | 0xff0d | 0xff8d | 0x20
        ) {
            typing.reset();
        }
        match keysym {
            0xff1b => Outcome::Close(None), // Escape
            0xff52 | 0xff54 => {
                // Up / Down
                let step = if keysym == 0xff52 { -1 } else { 1 };
                let from = self.popups[depth].highlighted;
                if let Some(row) = move_highlight(menu, &self.popups[depth].layout, from, step) {
                    self.highlight(depth, Some(row));
                }
                Outcome::Continue
            }
            0xff50 | 0xff57 => {
                // Home / End
                let last = keysym == 0xff57;
                if let Some(row) = edge_row(menu, &self.popups[depth].layout, last) {
                    self.highlight(depth, Some(row));
                }
                Outcome::Continue
            }
            0xff51 | 0xff08 => {
                // Left / BackSpace closes the submenu.
                if self.popups.len() > 1 {
                    let parent_entry = self.popups[depth].path.last().copied();
                    self.close_below(depth - 1);
                    let parent_row = self
                        .popups
                        .get(depth - 1)
                        .and_then(|popup| {
                            popup
                                .layout
                                .rows
                                .iter()
                                .position(|row| Some(row.entry) == parent_entry)
                        });
                    if let Some(row) = parent_row {
                        self.highlight(depth - 1, Some(row));
                    }
                }
                Outcome::Continue
            }
            0xff53 => {
                // Right opens the highlighted submenu.
                if let Some(row) = self.popups[depth].highlighted {
                    self.open_submenu(depth, row);
                }
                Outcome::Continue
            }
            0xff0d | 0xff8d | 0x20 => {
                // Return / KP_Enter / Space
                let Some(row) = self.popups[depth].highlighted else {
                    return Outcome::Continue;
                };
                match self.activate(depth, row) {
                    Some(command) => Outcome::Close(Some(command)),
                    None => Outcome::Continue,
                }
            }
            _ => {
                // Type-ahead: printable characters extend a 700 ms prefix and
                // move the highlight to the next matching label. Enter/Space
                // then activates it (native menus behave the same).
                let Some(ch) = super::keysym_char(keysym) else {
                    return Outcome::Continue;
                };
                if ch.is_control() {
                    return Outcome::Continue;
                }
                let text = typing.push(ch).to_lowercase();
                let from = self.popups[depth].highlighted;
                if let Some(row) = type_ahead(menu, &self.popups[depth].layout, from, &text) {
                    self.highlight(depth, Some(row));
                }
                Outcome::Continue
            }
        }
    }
}

/// Whether an event targets one of the popup windows.
fn other_is_popup(scene: &Scene<'_>, event: &Event) -> bool {
    match event {
        Event::Expose(event) => scene.popups.iter().any(|popup| popup.window == event.window),
        Event::ConfigureNotify(event) => scene
            .popups
            .iter()
            .any(|popup| popup.window == event.window),
        Event::EnterNotify(event) => scene.popups.iter().any(|popup| popup.window == event.event),
        Event::LeaveNotify(event) => scene.popups.iter().any(|popup| popup.window == event.event),
        _ => false,
    }
}

/// The BGRA rows `top..top + height` of a full-width popup buffer.
fn band_slice(buffer: &[u8], width: u16, top: i16, height: u16) -> &[u8] {
    let width = width as usize;
    let start = (top.max(0) as usize) * width * 4;
    let end = start + height as usize * width * 4;
    &buffer[start.min(buffer.len())..end.min(buffer.len())]
}

/// Wait for one X event, or return `None` after `timeout_ms`.
fn wait_event(conn: &RustConnection, timeout_ms: i32) -> Option<Event> {
    if let Ok(Some(event)) = conn.poll_for_event() {
        return Some(event);
    }
    let fd = conn.stream().as_raw_fd();
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    if unsafe { libc::poll(&mut poll, 1, timeout_ms) } <= 0 {
        return None;
    }
    conn.poll_for_event().ok().flatten()
}

/// Show `menu` and run its modal loop. `anchor` and `avoid` are client DIPs;
/// `dismiss` lets a `MenuEvent::Opened` hook close the popup. Returns the
/// chosen command, or `None` when the menu was dismissed.
///
/// `BAMBOO_UI_MENU_TIMEOUT_MS` makes the popup close itself after that many
/// milliseconds; it exists for the Linux smoke test (a menu normally waits for
/// the user).
#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    conn: &RustConnection,
    root: Window,
    owner: Window,
    gc: Gcontext,
    resources: &mut SoftwareResources,
    painter: &Painter,
    scale: f32,
    dpi: f32,
    depth: u8,
    visual: u32,
    keymap: &KeyMap,
    menu: &Menu,
    anchor: Point,
    avoid: Option<Rect>,
    dismiss: &mut bool,
    deferred: &mut Vec<Event>,
) -> Option<u32> {
    let bounds = work_area(conn, root);
    let (origin_x, origin_y) = client_origin(conn, owner, root);
    let anchor_screen = (
        origin_x + (anchor.x * scale).round() as i32,
        origin_y + (anchor.y * scale).round() as i32,
    );
    let avoid_screen = avoid.map(|rect| {
        (
            origin_x + (rect.left * scale).round() as i32,
            origin_y + (rect.top * scale).round() as i32,
            origin_x + (rect.right * scale).round() as i32,
            origin_y + (rect.bottom * scale).round() as i32,
        )
    });
    let atoms = popup_atoms(conn)?;
    let mut scene = Scene {
        conn,
        root,
        gc,
        depth,
        visual,
        scale,
        dpi,
        keymap,
        painter,
        resources,
        root_menu: menu,
        bounds,
        atoms,
        popups: Vec::new(),
    };
    let layout = scene.measure(menu);
    let viewport = layout.size.height.min(max_viewport(bounds, scale));
    let size = (pixels(layout.size.width, scale), pixels(viewport, scale));
    let (x, y) = place_root(anchor_screen, size, avoid_screen, bounds);
    scene.create_panel(Vec::new(), (x, y), layout)?;
    let root_window = scene.popups[0].window;
    let pointer_mask = EventMask::POINTER_MOTION
        | EventMask::BUTTON_PRESS
        | EventMask::BUTTON_RELEASE
        | EventMask::BUTTON1_MOTION
        | EventMask::BUTTON2_MOTION
        | EventMask::BUTTON3_MOTION;
    let grabbed = conn
        .grab_pointer(
            false,
            root_window,
            pointer_mask,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            0u32,
            0u32,
            0u32,
        )
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.status == GrabStatus::SUCCESS)
        .unwrap_or(false)
        && conn
            .grab_keyboard(false, root_window, 0u32, GrabMode::ASYNC, GrabMode::ASYNC)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.status == GrabStatus::SUCCESS)
            .unwrap_or(false);
    if !grabbed {
        for popup in scene.popups.drain(..) {
            let _ = conn.destroy_window(popup.window);
        }
        let _ = conn.flush();
        return None;
    }
    let deadline = std::env::var("BAMBOO_UI_MENU_TIMEOUT_MS")
        .ok()
        .and_then(|millis| millis.parse::<u64>().ok())
        .map(|millis| Instant::now() + Duration::from_millis(millis));
    let mut pressed: Option<(usize, usize)> = None;
    let mut typing = TypeAhead::default();
    let result = loop {
        if *dismiss {
            break None;
        }
        if let Some(deadline) = deadline
            && Instant::now() >= deadline
        {
            break None;
        }
        let Some(event) = wait_event(conn, 20) else {
            continue;
        };
        match event {
            Event::Expose(expose) => {
                if let Some(index) = scene
                    .popups
                    .iter()
                    .position(|popup| popup.window == expose.window)
                {
                    scene.repaint(index);
                }
            }
            Event::MotionNotify(motion) => {
                scene.hover(motion.root_x as i32, motion.root_y as i32);
            }
            Event::ButtonPress(press) => {
                let (x, y) = (press.root_x as i32, press.root_y as i32);
                // Wheel notches scroll a panel taller than the work area.
                if press.detail == 4 || press.detail == 5 {
                    if let Some(index) = scene.popups.iter().position(|popup| popup.contains(x, y))
                    {
                        scene.scroll_by(index, if press.detail == 4 { -1.0 } else { 1.0 });
                    }
                    continue;
                }
                match scene.popups.iter().position(|popup| popup.contains(x, y)) {
                    Some(index) => {
                        let point = scene.popups[index].layout_point(x, y, scale);
                        pressed =
                            row_at(&scene.popups[index].layout, point).map(|row| (index, row));
                    }
                    None => break None,
                }
            }
            Event::ButtonRelease(release) => {
                let (x, y) = (release.root_x as i32, release.root_y as i32);
                // The release that ends the click which opened the menu must
                // not select the row under the pointer.
                if let Some((panel, row)) = pressed.take() {
                    let over = scene
                        .popups
                        .get(panel)
                        .filter(|popup| popup.contains(x, y))
                        .and_then(|popup| row_at(&popup.layout, popup.layout_point(x, y, scale)));
                    if over == Some(row)
                        && let Some(menu) = scene.panel_menu(panel)
                        && !row_is_separator(menu, &scene.popups[panel].layout, row)
                        && let Some(command) = scene.activate(panel, row)
                    {
                        break Some(command);
                    }
                }
            }
            Event::KeyPress(key) => match scene.key(key.detail, key.state, &mut typing) {
                Outcome::Continue => {}
                Outcome::Close(command) => break command,
            },
            Event::DestroyNotify(destroy) => {
                if destroy.window == owner {
                    break None;
                }
            }
            other => {
                // Expose/ConfigureNotify for the owner window (the popup does
                // not cover its X state): the host re-dispatches these after
                // the menu closes.
                if !other_is_popup(&scene, &other) {
                    deferred.push(other);
                }
            }
        }
    };
    *dismiss = false;
    let _ = conn.ungrab_keyboard(0u32);
    let _ = conn.ungrab_pointer(0u32);
    for popup in scene.popups.drain(..) {
        let _ = conn.destroy_window(popup.window);
    }
    let _ = conn.flush();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::{MenuIcon, MenuItem};

    fn measure(menu: &Menu, painter: &Painter) -> PanelLayout {
        let mut resources = SoftwareResources::new();
        let mut scratch = [0u8; 4];
        let mut canvas = SoftwareCanvas::new(&mut scratch, 1, 1, 1.0, 96.0, &mut resources);
        layout_panel(menu, &mut canvas, painter)
    }

    #[test]
    fn layout_skips_edge_and_doubled_separators() {
        let menu = Menu::new()
            .separator()
            .item(1, "播放")
            .separator()
            .separator()
            .item(2, "暂停")
            .submenu("更多", Menu::new().item(3, "复制"))
            .separator();
        let painter = Painter::new();
        let layout = measure(&menu, &painter);
        let kinds: Vec<usize> = layout.rows.iter().map(|row| row.entry).collect();
        assert_eq!(kinds, vec![1, 2, 4, 5]);
        assert!(matches!(menu.entries()[3], MenuEntry::Separator));
        for pair in layout.rows.windows(2) {
            assert!(pair[0].rect.top < pair[1].rect.top);
        }
    }

    #[test]
    fn hit_testing_finds_items_and_separators() {
        let menu = Menu::new().item(1, "A").separator().item(2, "B");
        let painter = Painter::new();
        let layout = measure(&menu, &painter);
        let first = layout.rows[0].rect;
        let point = Point::new(first.left + 4.0, (first.top + first.bottom) / 2.0);
        assert_eq!(row_at(&layout, point), Some(0));
        let separator = layout.rows[1].rect;
        let point = Point::new(
            separator.left + 4.0,
            (separator.top + separator.bottom) / 2.0,
        );
        assert_eq!(row_at(&layout, point), Some(1));
        assert!(row_is_separator(&menu, &layout, 1));
        assert_eq!(row_at(&layout, Point::new(-5.0, 0.0)), None);
    }

    #[test]
    fn mnemonics_strip_the_marker_and_match() {
        assert_eq!(display_label("&File"), "File");
        assert_eq!(display_label("Save && Close"), "Save & Close");
        assert_eq!(mnemonic("&File"), Some('F'));
        assert_eq!(mnemonic("Save && Close"), None);
        assert_eq!(mnemonic("No key"), None);
    }

    #[test]
    fn highlight_moves_wrap_and_skip_disabled_rows() {
        let menu = Menu::new()
            .item(1, "One")
            .disabled_item(2, "Two")
            .item(3, "Three");
        let painter = Painter::new();
        let layout = measure(&menu, &painter);
        assert_eq!(first_enabled_row(&menu, &layout), Some(0));
        assert_eq!(move_highlight(&menu, &layout, None, 1), Some(0));
        assert_eq!(move_highlight(&menu, &layout, Some(0), 1), Some(2));
        assert_eq!(move_highlight(&menu, &layout, Some(2), 1), Some(0));
        assert_eq!(move_highlight(&menu, &layout, Some(0), -1), Some(2));
        assert_eq!(edge_row(&menu, &layout, false), Some(0));
        assert_eq!(edge_row(&menu, &layout, true), Some(2));
    }

    #[test]
    fn placement_flips_above_the_control_and_clamps() {
        let bounds = (0, 0, 1920, 1040);
        assert_eq!(
            place_root((200, 230), (240, 300), Some((200, 200, 320, 230)), bounds),
            (200, 230)
        );
        let (x, y) = place_root(
            (200, 980),
            (240, 300),
            Some((200, 950, 320, 980)),
            bounds,
        );
        assert_eq!((x, y), (200, 950 - 2 - 300));
        assert_eq!(
            place_root((1900, 1000), (240, 300), None, bounds),
            (1680, 740)
        );
        assert_eq!(place_root((100, 100), (240, 2000), None, bounds), (100, 0));
    }

    #[test]
    fn submenus_flip_left_at_the_right_edge() {
        let bounds = (0, 0, 1920, 1040);
        let parent = (900, 300, 200, 400);
        assert_eq!(place_submenu(parent, 320, (180, 240), bounds), (1098, 316));
        let parent = (1740, 300, 200, 400);
        assert_eq!(
            place_submenu(parent, 320, (180, 240), bounds),
            (1740 - 180 + 2, 316)
        );
    }

    #[test]
    fn type_ahead_matches_prefixes_and_cycles() {
        let menu = Menu::new()
            .item(1, "Save")
            .item(2, "Stop")
            .item(3, "Open");
        let painter = Painter::new();
        let layout = measure(&menu, &painter);
        assert_eq!(type_ahead(&menu, &layout, None, "s"), Some(0));
        assert_eq!(type_ahead(&menu, &layout, Some(0), "s"), Some(1));
        assert_eq!(type_ahead(&menu, &layout, Some(1), "s"), Some(0));
        assert_eq!(type_ahead(&menu, &layout, Some(0), "st"), Some(1));
        assert_eq!(type_ahead(&menu, &layout, None, "o"), Some(2));
        assert_eq!(type_ahead(&menu, &layout, None, "zz"), None);
        // Disabled rows are skipped.
        let menu = Menu::new()
            .disabled_item(1, "Save")
            .item(2, "Stop");
        let layout = measure(&menu, &painter);
        assert_eq!(type_ahead(&menu, &layout, None, "s"), Some(1));
        // A single character falls back to an `&` access key when no label
        // starts with it.
        let menu = Menu::new().item(1, "Make &New").item(2, "Close");
        let layout = measure(&menu, &painter);
        assert_eq!(type_ahead(&menu, &layout, None, "n"), Some(0));
        assert_eq!(type_ahead(&menu, &layout, None, "cl"), Some(1));
    }

    #[test]
    fn scroll_target_keeps_the_highlight_in_view() {
        // Fully visible: unchanged.
        assert_eq!(scroll_target(50.0, 80.0, 0.0, 100.0), 0.0);
        // Above the viewport: scroll up to its top.
        assert_eq!(scroll_target(10.0, 40.0, 30.0, 100.0), 10.0);
        // Below: scroll down the least distance.
        assert_eq!(scroll_target(140.0, 170.0, 0.0, 100.0), 70.0);
        // A viewport taller than the menu never scrolls.
        assert_eq!(scroll_target(0.0, 40.0, 0.0, 500.0), 0.0);
    }

    #[test]
    fn a_row_band_uploads_its_own_rows() {
        // 2px wide, 3 rows, each row a distinct value.
        let mut buffer = Vec::new();
        for row in 0..3u8 {
            for _ in 0..2 {
                buffer.extend_from_slice(&[row, row, row, 255]);
            }
        }
        let band = band_slice(&buffer, 2, 1, 1);
        assert_eq!(band.len(), 2 * 4);
        assert_eq!(&band[..4], &[1, 1, 1, 255]);
        assert_eq!(band_slice(&buffer, 2, 2, 1)[0], 2);
        assert!(band_slice(&buffer, 2, 3, 1).is_empty());
    }

    #[test]
    fn painting_fills_the_card_and_highlights_the_row() {
        let menu = Menu::new().item(1, "One").item(2, "Two");
        let painter = Painter::new();
        let mut resources = SoftwareResources::new();
        let layout = {
            let mut scratch = [0u8; 4];
            let mut canvas = SoftwareCanvas::new(&mut scratch, 1, 1, 1.0, 96.0, &mut resources);
            layout_panel(&menu, &mut canvas, &painter)
        };
        let w = layout.size.width as usize;
        let h = layout.size.height as usize;
        let mut buffer = vec![0u8; w * h * 4];
        {
            let mut canvas = SoftwareCanvas::new(&mut buffer, w, h, 1.0, 96.0, &mut resources);
            paint_panel(
                &mut canvas,
                &painter,
                &menu,
                &layout,
                Some(1),
                0.0,
                layout.size.height,
            );
        }
        let palette = painter.palette();
        let pixel = |x: usize, y: usize| {
            let index = (y * w + x) * 4;
            (buffer[index + 2], buffer[index + 1], buffer[index])
        };
        let x = w - 6;
        let first = layout.rows[0].rect;
        let second = layout.rows[1].rect;
        assert_eq!(
            pixel(x, ((first.top + first.bottom) / 2.0) as usize),
            (palette.card.r, palette.card.g, palette.card.b)
        );
        assert_eq!(
            pixel(x, ((second.top + second.bottom) / 2.0) as usize),
            (palette.row_hover.r, palette.row_hover.g, palette.row_hover.b)
        );
    }

    #[test]
    fn painting_draws_icons_and_check_marks() {
        let icon = MenuIcon::from_rgba(2, 2, [200u8, 40, 40, 255].repeat(4));
        let menu = Menu::new()
            .push(MenuItem::new(1, "Checked").checked(true))
            .push(MenuItem::new(2, "Icon").icon(icon))
            .submenu("More", Menu::new().item(3, "Nested"));
        let painter = Painter::new();
        let layout = measure(&menu, &painter);
        let w = layout.size.width as usize;
        let h = layout.size.height as usize;
        let mut resources = SoftwareResources::new();
        let mut buffer = vec![0u8; w * h * 4];
        {
            let mut canvas = SoftwareCanvas::new(&mut buffer, w, h, 1.0, 96.0, &mut resources);
            paint_panel(
                &mut canvas,
                &painter,
                &menu,
                &layout,
                None,
                0.0,
                layout.size.height,
            );
        }
        let card = painter.palette().card;
        let ink = buffer
            .chunks_exact(4)
            .filter(|pixel| pixel[2] != card.r || pixel[1] != card.g || pixel[0] != card.b)
            .count();
        assert!(ink > 20, "text, check marks and icons should paint");
    }
}
