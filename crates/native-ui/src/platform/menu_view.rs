// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Surface-independent menu layout and painting, shared by the X11 and Wayland
//! popup hosts: [`crate::menu::Menu`] entries become rows, and a software canvas
//! paints them with the application's theme. Placement helpers take screen
//! rectangles in pixels; each host supplies its own work area.
#![cfg_attr(feature = "wayland", allow(dead_code))]

use std::time::{Duration, Instant};

use crate::backend::{Canvas, ImageData, ImageId, TextAlign};
use crate::geometry::{Point, Rect, Size};
use crate::menu::{Menu, MenuEntry};
use crate::painter::Painter;

pub(crate) const PAD_X: f32 = 10.0;
pub(crate) const PAD_Y: f32 = 5.0;
pub(crate) const CHECK_W: f32 = 18.0;
pub(crate) const SHORTCUT_GAP: f32 = 24.0;
pub(crate) const SUBMENU_W: f32 = 14.0;
pub(crate) const ROW_MIN_H: f32 = 22.0;
pub(crate) const ROW_PAD_Y: f32 = 5.0;
pub(crate) const SEPARATOR_H: f32 = 9.0;
pub(crate) const HIGHLIGHT_INSET: f32 = 2.0;
pub(crate) const PANEL_OVERLAP: i32 = 2;
/// Free space kept above and below a scrolled panel inside the work area.
pub(crate) const VIEWPORT_EDGE: i32 = 4;
/// Height of the scroll-indicator band at a truncated panel's top/bottom.
pub(crate) const ARROW_BAND: f32 = 13.0;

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
pub(crate) fn visible_entries(menu: &Menu) -> Vec<usize> {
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
pub(crate) fn row_at(layout: &PanelLayout, point: Point) -> Option<usize> {
    layout
        .rows
        .iter()
        .position(|row| row.rect.contains_point(point))
}

/// Prefix typed while a menu is open; the buffer expires after 700 ms.
#[derive(Default)]
pub(crate) struct TypeAhead {
    text: String,
    at: Option<Instant>,
}

impl TypeAhead {
    pub(crate) fn  push(&mut self, ch: char) -> &str {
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

    pub(crate) fn  reset(&mut self) {
        self.text.clear();
        self.at = None;
    }
}

/// The next enabled row whose visible label starts with `text` (case
/// insensitive), cycling forward from `from`.
pub(crate) fn type_ahead(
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
pub(crate) fn scroll_target(row_top: f32, row_bottom: f32, scroll: f32, viewport: f32) -> f32 {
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
pub(crate) fn first_enabled_row(menu: &Menu, layout: &PanelLayout) -> Option<usize> {
    layout
        .rows
        .iter()
        .enumerate()
        .find_map(|(row, _)| enabled_row(menu, layout, row).then_some(row))
}

pub(crate) fn row_is_separator(menu: &Menu, layout: &PanelLayout, row: usize) -> bool {
    matches!(menu.entries()[layout.rows[row].entry], MenuEntry::Separator)
}

/// Whether the row at `row` can be highlighted and activated.
pub(crate) fn enabled_row(menu: &Menu, layout: &PanelLayout, row: usize) -> bool {
    match &menu.entries()[layout.rows[row].entry] {
        MenuEntry::Item(item) => !item.is_disabled(),
        MenuEntry::Submenu(submenu) => !submenu.is_disabled(),
        MenuEntry::Separator => false,
    }
}

/// Move the highlight by `step`, wrapping at the ends, skipping separators and
/// disabled rows.
pub(crate) fn move_highlight(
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
pub(crate) fn edge_row(menu: &Menu, layout: &PanelLayout, last: bool) -> Option<usize> {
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
pub(crate) fn menu_at<'a>(root: &'a Menu, path: &[usize]) -> Option<&'a Menu> {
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
pub(crate) fn pixels(dips: f32, scale: f32) -> i32 {
    (dips * scale).round().max(1.0) as i32
}
/// An icon cache key: the pixels plus their size.
pub(crate) fn icon_id(icon: &crate::menu::MenuIcon) -> ImageId {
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
