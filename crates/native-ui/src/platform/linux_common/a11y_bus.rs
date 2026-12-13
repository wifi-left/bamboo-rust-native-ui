// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! AT-SPI accessibility over D-Bus.
//!
//! Linux screen readers use AT-SPI, which lives on its **own** bus (the
//! address comes from `AT_SPI_BUS_ADDRESS` or `org.a11y.Bus.GetAddress` on the
//! session bus). The application registers its root object with
//! `org.a11y.atspi.Registry` through `org.a11y.atspi.Socket.Embed`; the
//! registry sets `org.a11y.atspi.Application.Id` on it.
//!
//! Node paths are **stable** (`/org/a11y/atspi/accessible/{id}`), assigned per
//! `(WidgetId, child)` and kept across refreshes, so a change event emitted on
//! a path still refers to the same element. One object per id serves
//! `Accessible` + `Component` (+ `Action`/`Value`); they read the current
//! snapshot from shared memory because the D-Bus methods run on the zbus
//! thread.
//!
//! After a refresh the host diffs the new tree against the previous one and
//! emits `org.a11y.atspi.Event.Object` signals: `StateChanged` for
//! focus/checked/selected/expanded, `PropertyChange` for name/description/
//! value, `TextChanged`/`TextCaretMoved`/`TextSelectionChanged` for text
//! fields, and `Announcement` for [`crate::Host::a11y_announce`]. Actions
//! (`DoAction`, `GrabFocus`, `SetCurrentValue`, `SetCaretOffset`,
//! `SetSelection`) are queued and delivered to [`crate::Host::a11y_action`] on
//! the UI thread through a self-pipe.
//!
//! Text elements (`Text`/`TextField`/`NumberField`) serve
//! `org.a11y.atspi.Text`; AT-SPI offsets are characters while
//! [`A11yNode::text_selection`] holds byte offsets, so the interface converts.
//! The tree is also announced to clients that build it in bulk through
//! `org.a11y.atspi.Cache` (`GetItems`, `AddAccessible`, `RemoveAccessible`).
//! Accessible attributes (toolkit, accessible id), the container-membership
//! relations the tree can express (`member-of`, `node-child-of`) and the
//! process locale are served.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::interface;
use zbus::zvariant::{OwnedObjectPath, Value};

use crate::a11y::{A11yAction, A11yActionKind, A11yNode, A11yRole};
use crate::WidgetId;

const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const CACHE_PATH: &str = "/org/a11y/atspi/cache";
const REGISTRY: &str = "org.a11y.atspi.Registry";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const VALUE: &str = "org.a11y.atspi.Value";
const TEXT: &str = "org.a11y.atspi.Text";
const CACHE: &str = "org.a11y.atspi.Cache";
const APPLICATION: &str = "org.a11y.atspi.Application";
const EVENT_OBJECT: &str = "org.a11y.atspi.Event.Object";
const TOOLKIT: &str = "bamboo-native-ui";
const ATSPI_VERSION: &str = "2.1";

/// AT-SPI text boundary types (`atspi-common` 0.14 `TextBoundaryType`).
const BOUNDARY_CHAR: u32 = 0;
const BOUNDARY_WORD_START: u32 = 1;
const BOUNDARY_WORD_END: u32 = 2;
const BOUNDARY_SENTENCE_START: u32 = 3;
const BOUNDARY_SENTENCE_END: u32 = 4;
const BOUNDARY_LINE_START: u32 = 5;
const BOUNDARY_LINE_END: u32 = 6;

/// AT-SPI role numbers (`atspi-common` 0.14 `Role`, `repr(u32)`).
fn role_of(role: A11yRole) -> (u32, &'static str) {
    match role {
        A11yRole::Button => (43, "push button"),
        A11yRole::Toggle => (7, "check box"),
        A11yRole::Slider => (51, "slider"),
        A11yRole::TextField => (79, "entry"),
        A11yRole::NumberField => (52, "spin button"),
        A11yRole::RadioGroup => (39, "panel"),
        A11yRole::TabList => (38, "page tab list"),
        A11yRole::List | A11yRole::MultiSelectList => (31, "list"),
        A11yRole::RadioItem => (44, "radio button"),
        A11yRole::TabItem => (37, "page tab"),
        A11yRole::ListItem => (32, "list item"),
        A11yRole::Tree => (65, "tree"),
        A11yRole::TreeItem => (91, "tree item"),
        A11yRole::Grid => (55, "table"),
        A11yRole::GridCell => (56, "table cell"),
        A11yRole::ColumnHeader => (10, "column header"),
        A11yRole::Heading => (83, "heading"),
        A11yRole::Group => (39, "panel"),
        A11yRole::Separator => (50, "separator"),
        A11yRole::Text => (29, "label"),
        A11yRole::ComboBox => (11, "combo box"),
        A11yRole::ProgressBar => (42, "progress bar"),
        A11yRole::MenuItem => (35, "menu item"),
        A11yRole::Menu => (33, "menu"),
        A11yRole::MenuBar => (34, "menu bar"),
        A11yRole::ToolBar => (63, "tool bar"),
        A11yRole::StatusBar => (54, "status bar"),
    }
}

/// AT-SPI state bit numbers (`atspi-common` 0.14 `State` bitflags).
const STATE_ACTIVE: u32 = 1;
const STATE_CHECKED: u32 = 4;
const STATE_COLLAPSED: u32 = 5;
const STATE_DEFUNCT: u32 = 6;
const STATE_EDITABLE: u32 = 7;
const STATE_ENABLED: u32 = 8;
const STATE_EXPANDABLE: u32 = 9;
const STATE_EXPANDED: u32 = 10;
const STATE_FOCUSABLE: u32 = 11;
const STATE_FOCUSED: u32 = 12;
const STATE_SELECTABLE: u32 = 22;
const STATE_SELECTED: u32 = 23;
const STATE_SENSITIVE: u32 = 24;
const STATE_SHOWING: u32 = 25;
const STATE_VISIBLE: u32 = 30;
const STATE_CHECKABLE: u32 = 41;
const STATE_READ_ONLY: u32 = 43;

fn set_bit(bits: &mut u64, bit: u32, on: bool) {
    if on {
        *bits |= 1u64 << bit;
    }
}

/// `au` state array: low 32 bits, then high 32 bits.
fn state_of(node: &A11yNode) -> Vec<u32> {
    let mut bits = 0u64;
    set_bit(&mut bits, STATE_ACTIVE, node.focused);
    set_bit(&mut bits, STATE_FOCUSED, node.focused);
    set_bit(&mut bits, STATE_FOCUSABLE, node.focusable);
    set_bit(&mut bits, STATE_ENABLED, node.enabled);
    set_bit(&mut bits, STATE_SENSITIVE, node.enabled);
    set_bit(&mut bits, STATE_SHOWING, !node.offscreen);
    set_bit(&mut bits, STATE_VISIBLE, !node.offscreen);
    set_bit(&mut bits, STATE_DEFUNCT, false);
    if let Some(checked) = node.checked {
        set_bit(&mut bits, STATE_CHECKABLE, true);
        set_bit(&mut bits, STATE_CHECKED, checked);
    }
    if let Some(selected) = node.selected {
        set_bit(&mut bits, STATE_SELECTABLE, true);
        set_bit(&mut bits, STATE_SELECTED, selected);
    }
    if let Some(expanded) = node.expanded {
        set_bit(&mut bits, STATE_EXPANDABLE, true);
        set_bit(&mut bits, STATE_EXPANDED, expanded);
        set_bit(&mut bits, STATE_COLLAPSED, !expanded);
    }
    let editable =
        matches!(node.role, A11yRole::TextField | A11yRole::NumberField) && !node.read_only;
    set_bit(&mut bits, STATE_EDITABLE, editable);
    set_bit(&mut bits, STATE_READ_ONLY, node.read_only);
    vec![bits as u32, (bits >> 32) as u32]
}

fn actions_of(node: &A11yNode) -> bool {
    matches!(
        node.role,
        A11yRole::Button
            | A11yRole::Toggle
            | A11yRole::MenuItem
            | A11yRole::RadioItem
            | A11yRole::TabItem
            | A11yRole::ListItem
            | A11yRole::TreeItem
            | A11yRole::GridCell
            | A11yRole::ComboBox
    )
}

fn primary_action(node: &A11yNode) -> A11yActionKind {
    if node.checked.is_some() {
        A11yActionKind::Toggle
    } else if node.selected.is_some() {
        A11yActionKind::Select
    } else {
        A11yActionKind::Invoke
    }
}

fn interfaces_of(node: &A11yNode) -> Vec<String> {
    let mut interfaces = vec![ACCESSIBLE.to_string(), COMPONENT.to_string()];
    if actions_of(node) {
        interfaces.push(ACTION.to_string());
    }
    if node.range.is_some() {
        interfaces.push(VALUE.to_string());
    }
    if text_of(node).is_some() {
        interfaces.push(TEXT.to_string());
    }
    interfaces
}

/// Text content a node publishes through AT-SPI `Text`: the value for an
/// entry, or the name for a plain text element. A text field without a value
/// has no text to serve.
fn text_of(node: &A11yNode) -> Option<&str> {
    match node.role {
        A11yRole::Text => Some(node.value.as_deref().unwrap_or(node.name.as_str())),
        A11yRole::TextField | A11yRole::NumberField => node.value.as_deref(),
        _ => None,
    }
}

/// Byte offset → character offset (code points), clamped down to a character
/// boundary. `text_selection` holds byte offsets; AT-SPI counts characters.
fn char_offset(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    text[..byte].chars().count()
}

/// Character offset → byte offset, clamped to the text.
fn byte_offset(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// A string slice between two character offsets (`end < 0` means the end).
fn char_slice(text: &str, start: i32, end: i32) -> &str {
    let total = char_count(text);
    let start = (start.max(0) as usize).min(total);
    let end = if end < 0 {
        total
    } else {
        (end as usize).min(total)
    };
    if start >= end {
        return "";
    }
    &text[byte_offset(text, start)..byte_offset(text, end)]
}

/// The caret as a character offset (the selection end), or the text end when
/// the element publishes no caret.
fn caret_chars(node: &A11yNode, text: &str) -> usize {
    node.text_selection
        .map(|(_, end)| char_offset(text, end))
        .unwrap_or_else(|| char_count(text))
}

/// The selected character range; `None` when collapsed or absent.
fn selection_chars(node: &A11yNode, text: &str) -> Option<(usize, usize)> {
    let (start, end) = node.text_selection?;
    let start = char_offset(text, start);
    let end = char_offset(text, end);
    (start != end).then_some((start.min(end), start.max(end)))
}

/// Only an enabled, editable entry that publishes a caret accepts
/// caret/selection writes.
fn text_writable(node: &A11yNode) -> bool {
    matches!(node.role, A11yRole::TextField | A11yRole::NumberField)
        && node.enabled
        && !node.read_only
        && node.text_selection.is_some()
}

fn word_char(ch: char) -> bool {
    ch.is_alphanumeric()
}

fn sentence_end(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?' | '。' | '！' | '？' | '…')
}

/// The maximal run of one character class around `offset`; a caret exactly on
/// a class boundary prefers the following run for `*_START` and the preceding
/// one for `*_END`.
fn run_span(
    chars: &[char],
    offset: usize,
    class: impl Fn(char) -> bool,
    prefer_before: bool,
) -> (usize, usize) {
    let n = chars.len();
    if n == 0 || offset >= n {
        return (n, n);
    }
    let mut index = offset;
    if prefer_before && offset > 0 && class(chars[offset - 1]) != class(chars[offset]) {
        index = offset - 1;
    }
    let kind = class(chars[index]);
    let mut start = index;
    while start > 0 && class(chars[start - 1]) == kind {
        start -= 1;
    }
    let mut end = index + 1;
    while end < n && class(chars[end]) == kind {
        end += 1;
    }
    (start, end)
}

fn word_span(chars: &[char], offset: usize, prefer_before: bool) -> (usize, usize) {
    run_span(chars, offset, word_char, prefer_before)
}

/// The line containing `offset`; a caret on a newline belongs to the next line
/// for `LINE_START` and the previous one for `LINE_END`.
fn line_span(chars: &[char], offset: usize, prefer_before: bool) -> (usize, usize) {
    let n = chars.len();
    if n == 0 || offset >= n {
        return (n, n);
    }
    let mut index = offset;
    if chars[index] == '\n' {
        if prefer_before {
            if index == 0 {
                return (0, 0);
            }
            index -= 1;
        } else {
            index += 1;
            if index >= n {
                return (n, n);
            }
        }
    }
    let mut start = index;
    while start > 0 && chars[start - 1] != '\n' {
        start -= 1;
    }
    let mut end = index;
    while end < n && chars[end] != '\n' {
        end += 1;
    }
    (start, end)
}

/// Sentence spans; a sentence ends after `.`/`!`/`?` (and the CJK forms) plus
/// their trailing spaces. A decimal point is not an ender because the next
/// character is not whitespace.
fn sentence_spans(chars: &[char]) -> Vec<(usize, usize)> {
    let n = chars.len();
    let mut spans = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < n {
        if sentence_end(chars[i]) {
            let mut end = i + 1;
            while end < n && chars[end].is_whitespace() && chars[end] != '\n' {
                end += 1;
            }
            if end == i + 1 && end < n {
                // The next character is not whitespace: an ender inside a word
                // ("3.14") does not split the sentence.
                i += 1;
                continue;
            }
            spans.push((start, end));
            start = end;
            i = end;
        } else {
            i += 1;
        }
    }
    if start < n {
        spans.push((start, n));
    }
    spans
}

fn sentence_span(chars: &[char], offset: usize, prefer_before: bool) -> (usize, usize) {
    let n = chars.len();
    if n == 0 || offset >= n {
        return (n, n);
    }
    let spans = sentence_spans(chars);
    let mut index = spans
        .iter()
        .rposition(|(start, _)| *start <= offset)
        .unwrap_or(0);
    if prefer_before && index > 0 && spans[index].0 == offset {
        index -= 1;
    }
    spans.get(index).copied().unwrap_or((n, n))
}

/// The unit at `offset` for `GetTextAtOffset`.
fn unit_span(chars: &[char], offset: usize, boundary: u32) -> (usize, usize) {
    let n = chars.len();
    let offset = offset.min(n);
    match boundary {
        BOUNDARY_CHAR => {
            if offset < n {
                (offset, offset + 1)
            } else {
                (n, n)
            }
        }
        BOUNDARY_WORD_START => word_span(chars, offset, false),
        BOUNDARY_WORD_END => word_span(chars, offset, true),
        BOUNDARY_SENTENCE_START => sentence_span(chars, offset, false),
        BOUNDARY_SENTENCE_END => sentence_span(chars, offset, true),
        BOUNDARY_LINE_START => line_span(chars, offset, false),
        BOUNDARY_LINE_END => line_span(chars, offset, true),
        _ => (offset, offset),
    }
}

/// The previous word for `GetTextBeforeOffset`: the unit ends at the current
/// word's start, so a caret inside a word looks at the word before it.
fn previous_word(chars: &[char], offset: usize) -> (usize, usize) {
    let (start, _) = word_span(chars, offset.min(chars.len()), false);
    let mut end = start;
    while end > 0 && !word_char(chars[end - 1]) {
        end -= 1;
    }
    let mut begin = end;
    while begin > 0 && word_char(chars[begin - 1]) {
        begin -= 1;
    }
    (begin, end)
}

fn next_word(chars: &[char], offset: usize) -> (usize, usize) {
    let (_, end) = word_span(chars, offset.min(chars.len()), false);
    let n = chars.len();
    let mut begin = end.min(n);
    while begin < n && !word_char(chars[begin]) {
        begin += 1;
    }
    let mut stop = begin;
    while stop < n && word_char(chars[stop]) {
        stop += 1;
    }
    (begin, stop)
}

fn previous_line(chars: &[char], offset: usize) -> (usize, usize) {
    let (start, _) = line_span(chars, offset.min(chars.len()), false);
    if start == 0 {
        return (0, 0);
    }
    line_span(chars, start - 1, true)
}

fn next_line(chars: &[char], offset: usize) -> (usize, usize) {
    let (_, end) = line_span(chars, offset.min(chars.len()), false);
    let n = chars.len();
    if end >= n {
        return (n, n);
    }
    line_span(chars, (end + 1).min(n), false)
}

fn previous_sentence(chars: &[char], offset: usize) -> (usize, usize) {
    let spans = sentence_spans(chars);
    if spans.is_empty() {
        return (0, 0);
    }
    // The span containing the offset; an offset at the very end belongs to
    // the last sentence.
    let index = spans
        .iter()
        .position(|(start, end)| offset >= *start && offset < *end)
        .unwrap_or(spans.len() - 1);
    if index == 0 {
        (0, 0)
    } else {
        spans[index - 1]
    }
}

fn next_sentence(chars: &[char], offset: usize) -> (usize, usize) {
    let spans = sentence_spans(chars);
    if spans.is_empty() {
        return (chars.len(), chars.len());
    }
    let index = spans
        .iter()
        .position(|(start, end)| offset >= *start && offset < *end)
        .unwrap_or(spans.len() - 1);
    spans
        .get(index + 1)
        .copied()
        .unwrap_or((chars.len(), chars.len()))
}

/// The text unit before/after `offset` for `GetTextBefore/AfterOffset`.
fn unit_before(chars: &[char], offset: usize, boundary: u32) -> (usize, usize) {
    match boundary {
        BOUNDARY_CHAR => {
            let offset = offset.min(chars.len());
            if offset == 0 {
                (0, 0)
            } else {
                (offset - 1, offset)
            }
        }
        BOUNDARY_WORD_START | BOUNDARY_WORD_END => previous_word(chars, offset),
        BOUNDARY_SENTENCE_START | BOUNDARY_SENTENCE_END => previous_sentence(chars, offset),
        BOUNDARY_LINE_START | BOUNDARY_LINE_END => previous_line(chars, offset),
        _ => (0, 0),
    }
}

fn unit_after(chars: &[char], offset: usize, boundary: u32) -> (usize, usize) {
    let n = chars.len();
    match boundary {
        BOUNDARY_CHAR => {
            let offset = offset.min(n);
            if offset >= n {
                (n, n)
            } else {
                (offset, offset + 1)
            }
        }
        BOUNDARY_WORD_START | BOUNDARY_WORD_END => next_word(chars, offset),
        BOUNDARY_SENTENCE_START | BOUNDARY_SENTENCE_END => next_sentence(chars, offset),
        BOUNDARY_LINE_START | BOUNDARY_LINE_END => next_line(chars, offset),
        _ => (n, n),
    }
}

/// The changed middle of two strings: the common byte prefix and the byte
/// ranges that differ. The suffix never overlaps the prefix.
fn text_change<'a>(old: &'a str, new: &'a str) -> (usize, &'a str, &'a str) {
    let prefix = old
        .char_indices()
        .zip(new.chars())
        .take_while(|((_, a), b)| a == b)
        .last()
        .map(|((byte, ch), _)| byte + ch.len_utf8())
        .unwrap_or(0);
    let old_rest = &old[prefix..];
    let new_rest = &new[prefix..];
    let suffix = old_rest
        .chars()
        .rev()
        .zip(new_rest.chars().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_tail = old_rest
        .chars()
        .rev()
        .take(suffix)
        .map(char::len_utf8)
        .sum::<usize>();
    let new_tail = new_rest
        .chars()
        .rev()
        .take(suffix)
        .map(char::len_utf8)
        .sum::<usize>();
    (prefix, &old[prefix..old.len() - old_tail], &new[prefix..new.len() - new_tail])
}

/// Screen-space extents in pixels for a node rectangle in DIPs.
fn extents_dip(tree: &Tree, rect: crate::Rect, coord_type: u32) -> (i32, i32, i32, i32) {
    let scale = tree.scale;
    let (ox, oy) = if coord_type == 0 {
        tree.origin
    } else {
        (0.0, 0.0)
    };
    let x = (ox + rect.left as f64 * scale).round() as i32;
    let y = (oy + rect.top as f64 * scale).round() as i32;
    let w = (rect.width() as f64 * scale).round() as i32;
    let h = (rect.height() as f64 * scale).round() as i32;
    (x, y, w.max(0), h.max(0))
}

/// The current tree with stable per-node ids.
struct Tree {
    nodes: Vec<A11yNode>,
    /// Stable id per node index.
    ids: Vec<u64>,
    /// Stable id → node index.
    current: HashMap<u64, usize>,
    /// `(WidgetId, child)` → stable id, kept across refreshes.
    keys: HashMap<(WidgetId, Option<usize>), u64>,
    next_id: u64,
    title: String,
    app_name: String,
    scale: f64,
    /// Client-area origin in root pixels.
    origin: (f64, f64),
    /// Client size in DIPs.
    size: (f64, f64),
}

impl Tree {
    fn node(&self, id: u64) -> Option<&A11yNode> {
        self.current
            .get(&id)
            .and_then(|index| self.nodes.get(*index))
    }

    fn root_indices(&self) -> Vec<usize> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.parent.is_none())
            .map(|(index, _)| index)
            .collect()
    }

    /// The node's position among its siblings (`-1` when unknown).
    fn index_in_parent(&self, id: u64) -> i32 {
        let Some(&index) = self.current.get(&id) else {
            return -1;
        };
        let siblings: Vec<usize> = match self.nodes.get(index).and_then(|node| node.parent) {
            Some(parent) => self
                .nodes
                .get(parent)
                .map(|parent| parent.children.clone())
                .unwrap_or_default(),
            None => self.root_indices(),
        };
        siblings
            .iter()
            .position(|sibling| *sibling == index)
            .map(|position| position as i32)
            .unwrap_or(-1)
    }

    fn path_of(id: u64) -> String {
        format!("/org/a11y/atspi/accessible/{id}")
    }

    fn references(&self, bus: &str, indices: &[usize]) -> Vec<(String, OwnedObjectPath)> {
        indices
            .iter()
            .filter_map(|index| {
                let id = self.ids.get(*index)?;
                OwnedObjectPath::try_from(Tree::path_of(*id))
                    .ok()
                    .map(|path| (bus.to_string(), path))
            })
            .collect()
    }
}

/// A signal the refresh emits after the tree changed.
#[derive(Debug, PartialEq)]
enum Emission {
    State {
        id: u64,
        kind: &'static str,
        on: bool,
    },
    Property {
        id: u64,
        kind: &'static str,
        text: String,
    },
    Announcement {
        text: String,
        assertive: bool,
    },
    /// `insert` appends text at `start`; otherwise `length` characters are
    /// removed there.
    TextChange {
        id: u64,
        insert: bool,
        start: usize,
        length: usize,
        text: String,
    },
    Caret {
        id: u64,
        position: usize,
    },
    Selection {
        id: u64,
    },
}

/// Compare the previous snapshot with the new tree and list the events to
/// emit. Nodes are matched by their stable id, so focus and value changes are
/// reported even though the node indices moved.
fn diff(previous: &[(u64, A11yNode)], tree: &Tree) -> Vec<Emission> {
    let mut events = Vec::new();
    let old_focus = previous
        .iter()
        .find(|(_, node)| node.focused)
        .map(|(id, _)| *id);
    let new_focus = tree
        .nodes
        .iter()
        .zip(tree.ids.iter())
        .find(|(node, _)| node.focused)
        .map(|(_, id)| *id);
    if old_focus != new_focus {
        if let Some(id) = old_focus {
            events.push(Emission::State {
                id,
                kind: "focused",
                on: false,
            });
        }
        if let Some(id) = new_focus {
            events.push(Emission::State {
                id,
                kind: "focused",
                on: true,
            });
        }
    }
    for (id, old) in previous {
        let Some(new) = tree.node(*id) else {
            continue;
        };
        if old.name != new.name {
            events.push(Emission::Property {
                id: *id,
                kind: "accessible-name",
                text: new.name.clone(),
            });
        }
        if old.description != new.description {
            events.push(Emission::Property {
                id: *id,
                kind: "accessible-description",
                text: new.description.clone().unwrap_or_default(),
            });
        }
        if old.value != new.value {
            events.push(Emission::Property {
                id: *id,
                kind: "accessible-value",
                text: new.value.clone().unwrap_or_default(),
            });
        }
        if old.range.map(|range| range.2) != new.range.map(|range| range.2) {
            events.push(Emission::Property {
                id: *id,
                kind: "accessible-value",
                text: new
                    .range
                    .map(|range| range.2.to_string())
                    .unwrap_or_default(),
            });
        }
        for (kind, before, after) in [
            ("checked", old.checked, new.checked),
            ("selected", old.selected, new.selected),
            ("expanded", old.expanded, new.expanded),
            ("enabled", Some(old.enabled), Some(new.enabled)),
        ] {
            if before != after {
                if let Some(on) = after {
                    events.push(Emission::State { id: *id, kind, on });
                }
            }
        }
        if let (Some(old_text), Some(new_text)) = (text_of(old), text_of(new)) {
            if old_text != new_text {
                let (prefix, removed, inserted) = text_change(old_text, new_text);
                let start = char_offset(old_text, prefix);
                if !removed.is_empty() {
                    events.push(Emission::TextChange {
                        id: *id,
                        insert: false,
                        start,
                        length: char_count(removed),
                        text: removed.to_string(),
                    });
                }
                if !inserted.is_empty() {
                    events.push(Emission::TextChange {
                        id: *id,
                        insert: true,
                        start,
                        length: char_count(inserted),
                        text: inserted.to_string(),
                    });
                }
            }
            // Only elements that publish a caret report caret/selection
            // changes; other values (a progress bar, a combo) carry none.
            if old.text_selection.is_some() || new.text_selection.is_some() {
                let old_caret = caret_chars(old, old_text);
                let new_caret = caret_chars(new, new_text);
                if old_caret != new_caret {
                    events.push(Emission::Caret {
                        id: *id,
                        position: new_caret,
                    });
                }
                if selection_chars(old, old_text) != selection_chars(new, new_text) {
                    events.push(Emission::Selection { id: *id });
                }
            }
        }
    }
    events
}

struct Shared {
    tree: Mutex<Tree>,
    applications: Mutex<i32>,
    bus: Mutex<String>,
    desktop: Mutex<(String, OwnedObjectPath)>,
    actions: Mutex<VecDeque<A11yAction>>,
    wake: UnixStream,
}

fn empty_ref() -> (String, OwnedObjectPath) {
    (
        String::new(),
        OwnedObjectPath::try_from("/").expect("root path"),
    )
}

/// AT-SPI relation type numbers (`atspi-common` `RelationType`).
const RELATION_MEMBER_OF: u32 = 5;
const RELATION_NODE_CHILD_OF: u32 = 7;

/// The process locale AT-SPI reports, from the standard environment variables
/// and falling back to `"C"`.
fn system_locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "C".to_string())
}

/// The `a{ss}` attributes AT-SPI exposes for one accessible object.
fn node_attributes(node: &A11yNode) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    attrs.insert("toolkit".to_string(), "bamboo-native-ui".to_string());
    let id = node
        .automation_id
        .clone()
        .unwrap_or_else(|| node.id.0.to_string());
    attrs.insert("accessible-id".to_string(), id);
    if let Some(child) = node.child {
        attrs.insert("child-index".to_string(), child.to_string());
    }
    if node.read_only {
        attrs.insert("read-only".to_string(), "true".to_string());
    }
    attrs
}

/// The relation subset the snapshot can express: a tree item belongs to its
/// tree (`node-child-of`), and a row/option/cell belongs to its container
/// (`member-of`). Other relations need data the snapshot does not carry.
fn node_relations(
    tree: &Tree,
    node: &A11yNode,
    bus: &str,
) -> Vec<(u32, Vec<(String, OwnedObjectPath)>)> {
    let Some(parent_index) = node.parent else {
        return Vec::new();
    };
    let (Some(&parent_id), Some(parent)) =
        (tree.ids.get(parent_index), tree.nodes.get(parent_index))
    else {
        return Vec::new();
    };
    let kind = if matches!(node.role, A11yRole::TreeItem)
        && matches!(parent.role, A11yRole::Tree)
    {
        RELATION_NODE_CHILD_OF
    } else if node.child.is_some()
        && matches!(
            parent.role,
            A11yRole::List
                | A11yRole::MultiSelectList
                | A11yRole::Tree
                | A11yRole::Grid
                | A11yRole::TabList
                | A11yRole::Menu
                | A11yRole::MenuBar
        )
    {
        RELATION_MEMBER_OF
    } else {
        return Vec::new();
    };
    let Ok(path) = OwnedObjectPath::try_from(Tree::path_of(parent_id)) else {
        return Vec::new();
    };
    vec![(kind, vec![(bus.to_string(), path)])]
}

impl Shared {
    fn bus_name(&self) -> String {
        self.bus.lock().map(|bus| bus.clone()).unwrap_or_default()
    }

    fn with_node<R>(&self, id: u64, f: impl FnOnce(&Tree, &A11yNode) -> R) -> Option<R> {
        let tree = self.tree.lock().ok()?;
        let node = tree.node(id)?;
        Some(f(&tree, node))
    }

    fn root_reference(&self) -> (String, OwnedObjectPath) {
        (
            self.bus_name(),
            OwnedObjectPath::try_from(ROOT_PATH).expect("root path"),
        )
    }

    fn push(&self, action: A11yAction) {
        if let Ok(mut actions) = self.actions.lock() {
            actions.push_back(action);
        }
        let mut wake = &self.wake;
        let _ = wake.write(&[1u8]);
    }
}

/// The accessibility bus connection and the served objects.
pub(crate) struct A11yBus {
    connection: Option<Connection>,
    shared: Arc<Shared>,
    /// Served node ids and their object paths.
    served: HashMap<u64, String>,
    /// Node ids that serve `org.a11y.atspi.Text`.
    text_served: HashSet<u64>,
    /// The snapshot of the previous refresh, for change events.
    previous: Vec<(u64, A11yNode)>,
}

impl A11yBus {
    /// Connect to the accessibility bus and register the root object. When no
    /// accessibility bus is available every call is a no-op.
    pub(crate) fn start(wake: UnixStream, app_name: String, title: String) -> Self {
        let shared = Arc::new(Shared {
            tree: Mutex::new(Tree {
                nodes: Vec::new(),
                ids: Vec::new(),
                current: HashMap::new(),
                keys: HashMap::new(),
                next_id: 1,
                title,
                app_name,
                scale: 1.0,
                origin: (0.0, 0.0),
                size: (0.0, 0.0),
            }),
            applications: Mutex::new(0),
            bus: Mutex::new(String::new()),
            desktop: Mutex::new(empty_ref()),
            actions: Mutex::new(VecDeque::new()),
            wake,
        });
        let mut bus = Self {
            connection: None,
            shared: shared.clone(),
            served: HashMap::new(),
            text_served: HashSet::new(),
            previous: Vec::new(),
        };
        let Some(connection) = connect_bus() else {
            return bus;
        };
        let name = connection
            .unique_name()
            .map(|name| name.to_string())
            .unwrap_or_default();
        if let Ok(mut slot) = shared.bus.lock() {
            *slot = name.clone();
        }
        let root = OwnedObjectPath::try_from(ROOT_PATH).expect("root path");
        let registered = connection
            .object_server()
            .at(
                ROOT_PATH,
                ApplicationInterface {
                    shared: shared.clone(),
                },
            )
            .is_ok()
            && connection
                .object_server()
                .at(
                    ROOT_PATH,
                    RootAccessible {
                        shared: shared.clone(),
                    },
                )
                .is_ok()
            && connection
                .object_server()
                .at(
                    ROOT_PATH,
                    RootComponent {
                        shared: shared.clone(),
                    },
                )
                .is_ok();
        if !registered {
            return bus;
        }
        // Clients that build the tree in bulk query the cache instead of
        // walking Accessible one call at a time. It is optional: the tree is
        // still served when the object cannot be registered.
        let _ = connection.object_server().at(
            CACHE_PATH,
            CacheInterface {
                shared: shared.clone(),
            },
        );
        if let Ok(reply) = connection.call_method(
            Some(REGISTRY),
            ROOT_PATH,
            Some("org.a11y.atspi.Socket"),
            "Embed",
            &((name.as_str(), root),),
        ) {
            if let Ok((service, path)) = reply.body().deserialize::<(String, OwnedObjectPath)>() {
                if let Ok(mut desktop) = shared.desktop.lock() {
                    *desktop = (service, path);
                }
            }
        }
        bus.connection = Some(connection);
        bus
    }

    pub(crate) fn active(&self) -> bool {
        self.connection.is_some()
    }

    pub(crate) fn drain(&self) -> Vec<A11yAction> {
        self.shared
            .actions
            .lock()
            .map(|mut actions| actions.drain(..).collect())
            .unwrap_or_default()
    }

    /// Replace the served tree with a fresh snapshot, add/remove objects and
    /// emit change events.
    pub(crate) fn refresh(
        &mut self,
        nodes: Vec<A11yNode>,
        scale: f64,
        origin: (f64, f64),
        size: (f64, f64),
        title: String,
    ) {
        let bus_name = self.shared.bus_name();
        let (events, to_add, to_remove, text_added, text_removed, cache_added, cache_removed) = {
            let Ok(mut tree) = self.shared.tree.lock() else {
                return;
            };
            tree.nodes = nodes;
            let keys: Vec<(WidgetId, Option<usize>)> =
                tree.nodes.iter().map(|node| (node.id, node.child)).collect();
            let mut ids = Vec::with_capacity(keys.len());
            tree.current.clear();
            for (index, key) in keys.into_iter().enumerate() {
                let id = match tree.keys.get(&key) {
                    Some(id) => *id,
                    None => {
                        let id = tree.next_id;
                        tree.next_id = tree.next_id.wrapping_add(1).max(1);
                        tree.keys.insert(key, id);
                        id
                    }
                };
                ids.push(id);
                tree.current.insert(id, index);
            }
            tree.ids = ids;
            tree.scale = scale.max(0.01);
            tree.origin = origin;
            tree.size = size;
            tree.title = title;
            let events = diff(&self.previous, &tree);
            let to_add: Vec<(u64, String)> = tree
                .current
                .keys()
                .filter(|id| !self.served.contains_key(id))
                .map(|id| (*id, Tree::path_of(*id)))
                .collect();
            let to_remove: Vec<(u64, String)> = self
                .served
                .iter()
                .filter(|(id, _)| !tree.current.contains_key(id))
                .map(|(id, path)| (*id, path.clone()))
                .collect();
            let text_added: Vec<(u64, String)> = tree
                .current
                .keys()
                .filter(|id| !self.text_served.contains(id))
                .filter(|id| tree.node(**id).and_then(text_of).is_some())
                .map(|id| (*id, Tree::path_of(*id)))
                .collect();
            let text_removed: Vec<(u64, String)> = self
                .text_served
                .iter()
                .filter(|id| !tree.current.contains_key(id))
                .map(|id| (*id, Tree::path_of(*id)))
                .collect();
            let cache_added: Vec<CacheItem> = to_add
                .iter()
                .filter_map(|(id, _)| cache_item(&tree, &bus_name, *id))
                .collect();
            let cache_removed: Vec<(String, OwnedObjectPath)> = to_remove
                .iter()
                .filter_map(|(_, path)| {
                    OwnedObjectPath::try_from(path.as_str())
                        .ok()
                        .map(|path| (bus_name.clone(), path))
                })
                .collect();
            (
                events,
                to_add,
                to_remove,
                text_added,
                text_removed,
                cache_added,
                cache_removed,
            )
        };
        let Some(connection) = self.connection.as_ref() else {
            return;
        };
        for (id, path) in to_remove {
            let _ = connection
                .object_server()
                .remove::<NodeAccessible, _>(path.as_str());
            let _ = connection
                .object_server()
                .remove::<NodeComponent, _>(path.as_str());
            let _ = connection
                .object_server()
                .remove::<NodeAction, _>(path.as_str());
            let _ = connection
                .object_server()
                .remove::<NodeValue, _>(path.as_str());
            self.served.remove(&id);
        }
        for (id, path) in text_removed {
            let _ = connection
                .object_server()
                .remove::<NodeText, _>(path.as_str());
            self.text_served.remove(&id);
        }
        for (id, path) in to_add {
            let accessible = NodeAccessible {
                shared: self.shared.clone(),
                id,
            };
            let component = NodeComponent {
                shared: self.shared.clone(),
                id,
            };
            let action = NodeAction {
                shared: self.shared.clone(),
                id,
            };
            let value = NodeValue {
                shared: self.shared.clone(),
                id,
            };
            let ok = connection
                .object_server()
                .at(path.as_str(), accessible)
                .is_ok()
                && connection
                    .object_server()
                    .at(path.as_str(), component)
                    .is_ok()
                && connection
                    .object_server()
                    .at(path.as_str(), action)
                    .is_ok()
                && connection
                    .object_server()
                    .at(path.as_str(), value)
                    .is_ok();
            if ok {
                self.served.insert(id, path);
            }
        }
        for (id, path) in text_added {
            let ok = connection
                .object_server()
                .at(
                    path.as_str(),
                    NodeText {
                        shared: self.shared.clone(),
                        id,
                    },
                )
                .is_ok();
            if ok {
                self.text_served.insert(id);
            }
        }
        for (service, path) in cache_removed {
            let _ = connection.emit_signal(
                None::<&str>,
                CACHE_PATH,
                CACHE,
                "RemoveAccessible",
                &((service, path),),
            );
        }
        for item in cache_added {
            let _ = connection.emit_signal(
                None::<&str>,
                CACHE_PATH,
                CACHE,
                "AddAccessible",
                &(item,),
            );
        }
        for event in events {
            self.emit(event);
        }
        if let Ok(tree) = self.shared.tree.lock() {
            self.previous = tree
                .ids
                .iter()
                .copied()
                .zip(tree.nodes.iter().cloned())
                .collect();
        }
    }

    /// Emit an AT-SPI announcement (`Host::a11y_announce`). `assertive`
    /// interrupts the current utterance.
    pub(crate) fn announce(&self, text: String, assertive: bool) {
        self.emit(Emission::Announcement { text, assertive });
    }

    fn emit(&self, event: Emission) {
        let Some(connection) = self.connection.as_ref() else {
            return;
        };
        let (path, signal, body) = match event {
            Emission::State { id, kind, on } => (
                Tree::path_of(id),
                "StateChanged",
                EventBody {
                    kind,
                    detail1: i32::from(on),
                    detail2: 0,
                    any_data: Value::from(""),
                    properties: HashMap::new(),
                },
            ),
            Emission::Property { id, kind, text } => (
                Tree::path_of(id),
                "PropertyChange",
                EventBody {
                    kind,
                    detail1: 0,
                    detail2: 0,
                    any_data: Value::from(text),
                    properties: HashMap::new(),
                },
            ),
            Emission::Announcement { text, assertive } => (
                ROOT_PATH.to_string(),
                "Announcement",
                EventBody {
                    kind: "",
                    detail1: i32::from(assertive),
                    detail2: 0,
                    any_data: Value::from(text),
                    properties: HashMap::new(),
                },
            ),
            Emission::TextChange {
                id,
                insert,
                start,
                length,
                text,
            } => (
                Tree::path_of(id),
                "TextChanged",
                EventBody {
                    kind: if insert { "insert" } else { "delete" },
                    detail1: start as i32,
                    detail2: length as i32,
                    any_data: Value::from(text),
                    properties: HashMap::new(),
                },
            ),
            Emission::Caret { id, position } => (
                Tree::path_of(id),
                "TextCaretMoved",
                EventBody {
                    kind: "",
                    detail1: position as i32,
                    detail2: 0,
                    any_data: Value::from(""),
                    properties: HashMap::new(),
                },
            ),
            Emission::Selection { id } => (
                Tree::path_of(id),
                "TextSelectionChanged",
                EventBody {
                    kind: "",
                    detail1: 0,
                    detail2: 0,
                    any_data: Value::from(""),
                    properties: HashMap::new(),
                },
            ),
        };
        let _ = connection.emit_signal(
            None::<&str>,
            path.as_str(),
            EVENT_OBJECT,
            signal,
            &body,
        );
    }
}

/// The AT-SPI event body: `(s detail1 i detail2 i any-data v properties a{sv})`.
#[derive(serde::Serialize, zbus::zvariant::Type)]
struct EventBody<'a> {
    kind: &'a str,
    detail1: i32,
    detail2: i32,
    any_data: Value<'a>,
    properties: HashMap<String, Value<'a>>,
}

fn connect_bus() -> Option<Connection> {
    let from_env = std::env::var("AT_SPI_BUS_ADDRESS")
        .ok()
        .filter(|address| !address.is_empty());
    let address = match from_env {
        Some(address) => address,
        None => {
            let session = Connection::session().ok()?;
            let reply = session
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.a11y.Bus"),
                    "GetAddress",
                    &(),
                )
                .ok()?;
            reply.body().deserialize::<String>().ok()?
        }
    };
    zbus::blocking::connection::Builder::address(address.as_str())
        .ok()?
        .build()
        .ok()
}

/// `org.a11y.atspi.Application` on the root object.
struct ApplicationInterface {
    shared: Arc<Shared>,
}

#[interface(name = "org.a11y.atspi.Application")]
impl ApplicationInterface {
    #[zbus(property)]
    fn toolkit_name(&self) -> String {
        TOOLKIT.to_string()
    }

    #[zbus(property)]
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    #[zbus(property)]
    fn atspi_version(&self) -> String {
        ATSPI_VERSION.to_string()
    }

    #[zbus(property)]
    fn id(&self) -> i32 {
        self.shared.applications.lock().map(|id| *id).unwrap_or(0)
    }

    #[zbus(property)]
    fn set_id(&self, id: i32) {
        if let Ok(mut slot) = self.shared.applications.lock() {
            *slot = id;
        }
    }
}

/// `org.a11y.atspi.Accessible` on the application root.
struct RootAccessible {
    shared: Arc<Shared>,
}

#[interface(name = "org.a11y.atspi.Accessible")]
impl RootAccessible {
    #[zbus(property)]
    fn name(&self) -> String {
        self.shared
            .tree
            .lock()
            .map(|tree| tree.title.clone())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn description(&self) -> String {
        self.shared
            .tree
            .lock()
            .map(|tree| tree.app_name.clone())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn parent(&self) -> (String, OwnedObjectPath) {
        self.shared
            .desktop
            .lock()
            .map(|desktop| desktop.clone())
            .unwrap_or_else(|_| empty_ref())
    }

    #[zbus(property)]
    fn child_count(&self) -> i32 {
        self.shared
            .tree
            .lock()
            .map(|tree| tree.root_indices().len() as i32)
            .unwrap_or(0)
    }

    #[zbus(property)]
    fn locale(&self) -> String {
        system_locale()
    }

    #[zbus(property)]
    fn accessible_id(&self) -> String {
        "bamboo-root".to_string()
    }

    fn get_role(&self) -> u32 {
        75
    }

    fn get_role_name(&self) -> String {
        "application".to_string()
    }

    fn get_localized_role_name(&self) -> String {
        "application".to_string()
    }

    fn get_state(&self) -> Vec<u32> {
        let mut bits = 0u64;
        for bit in [STATE_SHOWING, STATE_VISIBLE, STATE_ENABLED, STATE_SENSITIVE] {
            set_bit(&mut bits, bit, true);
        }
        vec![bits as u32, (bits >> 32) as u32]
    }

    fn get_interfaces(&self) -> Vec<String> {
        vec![
            ACCESSIBLE.to_string(),
            COMPONENT.to_string(),
            APPLICATION.to_string(),
        ]
    }

    fn get_attributes(&self) -> HashMap<String, String> {
        let mut attrs = HashMap::new();
        attrs.insert("toolkit".to_string(), "bamboo-native-ui".to_string());
        if let Ok(tree) = self.shared.tree.lock() {
            attrs.insert("app".to_string(), tree.app_name.clone());
        }
        attrs
    }

    fn get_application(&self) -> ((String, OwnedObjectPath),) {
        (self.shared.root_reference(),)
    }

    /// The application root has no relations of its own; its children carry
    /// the `member-of`/`node-child-of` relations.
    fn get_relation_set(&self) -> Vec<(u32, Vec<(String, OwnedObjectPath)>)> {
        Vec::new()
    }

    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        let Ok(tree) = self.shared.tree.lock() else {
            return Vec::new();
        };
        let bus = self.shared.bus_name();
        tree.references(&bus, &tree.root_indices())
    }

    fn get_child_at_index(&self, index: i32) -> ((String, OwnedObjectPath),) {
        let Ok(tree) = self.shared.tree.lock() else {
            return (empty_ref(),);
        };
        match usize::try_from(index)
            .ok()
            .and_then(|index| tree.root_indices().get(index).copied())
        {
            Some(index) => {
                let bus = self.shared.bus_name();
                (
                    tree.references(&bus, &[index])
                        .into_iter()
                        .next()
                        .unwrap_or_else(empty_ref),
                )
            }
            None => (empty_ref(),),
        }
    }

    fn get_index_in_parent(&self) -> i32 {
        -1
    }
}

/// `org.a11y.atspi.Component` on the application root (the client area).
struct RootComponent {
    shared: Arc<Shared>,
}

#[interface(name = "org.a11y.atspi.Component")]
impl RootComponent {
    fn contains(&self, x: i32, y: i32, coord_type: u32) -> bool {
        let Ok(tree) = self.shared.tree.lock() else {
            return false;
        };
        let (x0, y0, w, h) = root_extents(&tree, coord_type);
        x >= x0 && y >= y0 && x < x0 + w && y < y0 + h
    }

    fn get_accessible_at_point(
        &self,
        _x: i32,
        _y: i32,
        _coord_type: u32,
    ) -> ((String, OwnedObjectPath),) {
        (self.shared.root_reference(),)
    }

    fn get_extents(&self, coord_type: u32) -> ((i32, i32, i32, i32),) {
        let extents = self
            .shared
            .tree
            .lock()
            .map(|tree| root_extents(&tree, coord_type))
            .unwrap_or((0, 0, 0, 0));
        (extents,)
    }

    fn get_layer(&self) -> u32 {
        0
    }

    fn grab_focus(&self) -> bool {
        false
    }

    fn scroll_to(&self, _scroll_type: u32) -> bool {
        false
    }

    fn scroll_to_point(&self, _coord_type: u32, _x: i32, _y: i32) -> bool {
        false
    }
}

fn root_extents(tree: &Tree, coord_type: u32) -> (i32, i32, i32, i32) {
    let (ox, oy) = if coord_type == 0 {
        tree.origin
    } else {
        (0.0, 0.0)
    };
    (
        ox.round() as i32,
        oy.round() as i32,
        (tree.size.0 * tree.scale).round() as i32,
        (tree.size.1 * tree.scale).round() as i32,
    )
}

/// `org.a11y.atspi.Accessible` on one node.
struct NodeAccessible {
    shared: Arc<Shared>,
    id: u64,
}

impl NodeAccessible {
    fn display_name(&self) -> String {
        self.shared
            .with_node(self.id, |_, node| node.name.clone())
            .unwrap_or_default()
    }

    fn description_text(&self) -> String {
        self.shared
            .with_node(self.id, |_, node| {
                node.description.clone().unwrap_or_default()
            })
            .unwrap_or_default()
    }

    fn children(&self) -> Vec<usize> {
        self.shared
            .with_node(self.id, |_, node| node.children.clone())
            .unwrap_or_default()
    }
}

#[interface(name = "org.a11y.atspi.Accessible")]
impl NodeAccessible {
    #[zbus(property)]
    fn name(&self) -> String {
        self.display_name()
    }

    #[zbus(property)]
    fn description(&self) -> String {
        self.description_text()
    }

    #[zbus(property)]
    fn parent(&self) -> (String, OwnedObjectPath) {
        self.shared
            .with_node(self.id, |tree, node| {
                let parent = match node.parent {
                    Some(parent) => tree.ids.get(parent).copied(),
                    None => None,
                };
                match parent {
                    Some(id) => {
                        let bus = self.shared.bus_name();
                        OwnedObjectPath::try_from(Tree::path_of(id))
                            .map(|path| (bus, path))
                            .unwrap_or_else(|_| empty_ref())
                    }
                    None => self.shared.root_reference(),
                }
            })
            .unwrap_or_else(empty_ref)
    }

    #[zbus(property)]
    fn child_count(&self) -> i32 {
        self.children().len() as i32
    }

    #[zbus(property)]
    fn locale(&self) -> String {
        system_locale()
    }

    #[zbus(property)]
    fn accessible_id(&self) -> String {
        self.shared
            .with_node(self.id, |_, node| {
                node.automation_id
                    .clone()
                    .unwrap_or_else(|| node.id.0.to_string())
            })
            .unwrap_or_default()
    }

    fn get_role(&self) -> u32 {
        self.shared
            .with_node(self.id, |_, node| role_of(node.role).0)
            .unwrap_or(0)
    }

    fn get_role_name(&self) -> String {
        self.shared
            .with_node(self.id, |_, node| role_of(node.role).1.to_string())
            .unwrap_or_default()
    }

    fn get_localized_role_name(&self) -> String {
        self.get_role_name()
    }

    fn get_state(&self) -> Vec<u32> {
        self.shared
            .with_node(self.id, |_, node| state_of(node))
            .unwrap_or_else(|| vec![0, 0])
    }

    fn get_interfaces(&self) -> Vec<String> {
        self.shared
            .with_node(self.id, |_, node| interfaces_of(node))
            .unwrap_or_else(|| vec![ACCESSIBLE.to_string()])
    }

    fn get_attributes(&self) -> HashMap<String, String> {
        self.shared
            .with_node(self.id, |_, node| node_attributes(node))
            .unwrap_or_default()
    }

    fn get_application(&self) -> ((String, OwnedObjectPath),) {
        (self.shared.root_reference(),)
    }

    fn get_relation_set(&self) -> Vec<(u32, Vec<(String, OwnedObjectPath)>)> {
        self.shared
            .with_node(self.id, |tree, node| {
                node_relations(tree, node, &self.shared.bus_name())
            })
            .unwrap_or_default()
    }

    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        let children = self.children();
        let Ok(tree) = self.shared.tree.lock() else {
            return Vec::new();
        };
        let bus = self.shared.bus_name();
        tree.references(&bus, &children)
    }

    fn get_child_at_index(&self, index: i32) -> ((String, OwnedObjectPath),) {
        let children = self.children();
        match usize::try_from(index)
            .ok()
            .and_then(|index| children.get(index).copied())
        {
            Some(child) => {
                let Ok(tree) = self.shared.tree.lock() else {
                    return (empty_ref(),);
                };
                let bus = self.shared.bus_name();
                (
                    tree.references(&bus, &[child])
                        .into_iter()
                        .next()
                        .unwrap_or_else(empty_ref),
                )
            }
            None => (empty_ref(),),
        }
    }

    fn get_index_in_parent(&self) -> i32 {
        self.shared
            .with_node(self.id, |tree, node| {
                let siblings: Vec<usize> = match node.parent {
                    Some(parent) => tree
                        .nodes
                        .get(parent)
                        .map(|parent| parent.children.clone())
                        .unwrap_or_default(),
                    None => tree.root_indices(),
                };
                siblings
                    .iter()
                    .position(|index| tree.ids.get(*index) == Some(&self.id))
                    .map(|position| position as i32)
                    .unwrap_or(-1)
            })
            .unwrap_or(-1)
    }
}

/// `org.a11y.atspi.Component` on one node.
struct NodeComponent {
    shared: Arc<Shared>,
    id: u64,
}

impl NodeComponent {
    fn extents(&self, coord_type: u32) -> (i32, i32, i32, i32) {
        self.shared
            .with_node(self.id, |tree, node| extents_dip(tree, node.rect, coord_type))
            .unwrap_or((0, 0, 0, 0))
    }
}

#[interface(name = "org.a11y.atspi.Component")]
impl NodeComponent {
    fn contains(&self, x: i32, y: i32, coord_type: u32) -> bool {
        let (x0, y0, w, h) = self.extents(coord_type);
        x >= x0 && y >= y0 && x < x0 + w && y < y0 + h
    }

    fn get_accessible_at_point(
        &self,
        _x: i32,
        _y: i32,
        _coord_type: u32,
    ) -> ((String, OwnedObjectPath),) {
        let bus = self.shared.bus_name();
        match OwnedObjectPath::try_from(Tree::path_of(self.id)) {
            Ok(path) => ((bus, path),),
            Err(_) => (empty_ref(),),
        }
    }

    fn get_extents(&self, coord_type: u32) -> ((i32, i32, i32, i32),) {
        (self.extents(coord_type),)
    }

    fn get_layer(&self) -> u32 {
        0
    }

    fn grab_focus(&self) -> bool {
        let action = self.shared.with_node(self.id, |_, node| A11yAction {
            kind: A11yActionKind::Focus,
            id: node.id,
            child: node.child,
            value: None,
            number: None,
        });
        match action {
            Some(action) => {
                self.shared.push(action);
                true
            }
            None => false,
        }
    }

    fn scroll_to(&self, _scroll_type: u32) -> bool {
        false
    }

    fn scroll_to_point(&self, _coord_type: u32, _x: i32, _y: i32) -> bool {
        false
    }
}

/// `org.a11y.atspi.Action` on one node.
struct NodeAction {
    shared: Arc<Shared>,
    id: u64,
}

impl NodeAction {
    fn actionable(&self) -> bool {
        self.shared
            .with_node(self.id, |_, node| actions_of(node))
            .unwrap_or(false)
    }
}

#[interface(name = "org.a11y.atspi.Action")]
impl NodeAction {
    #[zbus(property, name = "NActions")]
    fn n_actions(&self) -> i32 {
        i32::from(self.actionable())
    }

    fn get_name(&self, _index: i32) -> String {
        "click".to_string()
    }

    fn get_localized_name(&self, _index: i32) -> String {
        "click".to_string()
    }

    fn get_description(&self, _index: i32) -> String {
        String::new()
    }

    fn get_key_binding(&self, _index: i32) -> String {
        String::new()
    }

    fn get_actions(&self) -> Vec<(String, String, String)> {
        if self.actionable() {
            vec![("click".to_string(), String::new(), String::new())]
        } else {
            Vec::new()
        }
    }

    fn do_action(&self, index: i32) -> bool {
        if index != 0 || !self.actionable() {
            return false;
        }
        let action = self.shared.with_node(self.id, |_, node| A11yAction {
            kind: primary_action(node),
            id: node.id,
            child: node.child,
            value: None,
            number: None,
        });
        match action {
            Some(action) => {
                self.shared.push(action);
                true
            }
            None => false,
        }
    }
}

/// `org.a11y.atspi.Value` on one node with a range.
struct NodeValue {
    shared: Arc<Shared>,
    id: u64,
}

impl NodeValue {
    fn range(&self) -> Option<(f64, f64, f64)> {
        self.shared
            .with_node(self.id, |_, node| node.range)
            .flatten()
    }
}

#[interface(name = "org.a11y.atspi.Value")]
impl NodeValue {
    #[zbus(property)]
    fn current_value(&self) -> f64 {
        self.range().map(|range| range.2).unwrap_or(0.0)
    }

    #[zbus(property)]
    fn set_current_value(&self, value: f64) {
        let action = self.shared.with_node(self.id, |_, node| {
            let clamped = node.range.map(|range| value.clamp(range.0, range.1));
            A11yAction {
                kind: A11yActionKind::SetValue,
                id: node.id,
                child: node.child,
                value: Some(value.to_string()),
                number: clamped,
            }
        });
        if let Some(action) = action {
            self.shared.push(action);
        }
    }

    #[zbus(property)]
    fn maximum_value(&self) -> f64 {
        self.range().map(|range| range.1).unwrap_or(0.0)
    }

    #[zbus(property)]
    fn minimum_value(&self) -> f64 {
        self.range().map(|range| range.0).unwrap_or(0.0)
    }

    #[zbus(property)]
    fn minimum_increment(&self) -> f64 {
        let Some((min, max, _)) = self.range() else {
            return 0.0;
        };
        ((max - min) / 100.0).max(0.0)
    }
}

/// `org.a11y.atspi.Text` on one text element. AT-SPI counts characters while
/// the snapshot's caret/selection hold byte offsets, so every method converts.
struct NodeText {
    shared: Arc<Shared>,
    id: u64,
}

impl NodeText {
    fn snapshot<R>(&self, f: impl FnOnce(&Tree, &A11yNode, &str) -> R) -> Option<R> {
        self.shared
            .with_node(self.id, |tree, node| {
                text_of(node).map(|text| f(tree, node, text))
            })
            .flatten()
    }

    fn slice(&self, start: i32, end: i32) -> String {
        self.snapshot(|_, _, text| char_slice(text, start, end).to_string())
            .unwrap_or_default()
    }

    fn unit_text(
        &self,
        offset: i32,
        boundary: u32,
        select: fn(&[char], usize, u32) -> (usize, usize),
    ) -> (String, i32, i32) {
        let Some(result) = self.snapshot(|_, _, text| {
            let chars: Vec<char> = text.chars().collect();
            let (start, end) = select(&chars, offset.max(0) as usize, boundary);
            let text: String = chars
                .get(start..end)
                .map(|slice| slice.iter().collect())
                .unwrap_or_default();
            (text, start as i32, end as i32)
        }) else {
            return (String::new(), 0, 0);
        };
        result
    }

    /// Queue a caret/selection write; only an editable entry that publishes a
    /// caret accepts one.
    fn queue_selection(&self, start: usize, end: usize) -> bool {
        let action = self
            .shared
            .with_node(self.id, |_, node| {
                if !text_writable(node) {
                    return None;
                }
                let count = text_of(node).map(char_count).unwrap_or(0);
                let start = start.min(count);
                let end = end.min(count);
                Some(A11yAction {
                    kind: A11yActionKind::SetTextSelection {
                        start: start.min(end),
                        end: start.max(end),
                    },
                    id: node.id,
                    child: node.child,
                    value: None,
                    number: None,
                })
            })
            .flatten();
        match action {
            Some(action) => {
                self.shared.push(action);
                true
            }
            None => false,
        }
    }
}

#[interface(name = "org.a11y.atspi.Text")]
impl NodeText {
    #[zbus(property)]
    fn character_count(&self) -> i32 {
        self.snapshot(|_, _, text| char_count(text) as i32)
            .unwrap_or(0)
    }

    #[zbus(property)]
    fn caret_offset(&self) -> i32 {
        self.snapshot(|_, node, text| caret_chars(node, text) as i32)
            .unwrap_or(0)
    }

    /// `Properties.Set("CaretOffset")` and the `SetCaretOffset` method both
    /// move the caret; they share the queued action.
    #[zbus(property)]
    fn set_caret_offset(&self, offset: i32) {
        let _ = self.set_caret(offset);
    }

    #[zbus(name = "SetCaretOffset")]
    fn set_caret(&self, offset: i32) -> bool {
        let offset = offset.max(0) as usize;
        self.queue_selection(offset, offset)
    }

    fn get_string(&self, start_offset: i32, end_offset: i32) -> String {
        self.slice(start_offset, end_offset)
    }

    /// The deprecated spelling of `GetString`; clients still call it.
    fn get_text(&self, start_offset: i32, end_offset: i32) -> String {
        self.slice(start_offset, end_offset)
    }

    fn get_text_at_offset(&self, offset: i32, boundary_type: u32) -> (String, i32, i32) {
        self.unit_text(offset, boundary_type, unit_span)
    }

    fn get_text_before_offset(&self, offset: i32, boundary_type: u32) -> (String, i32, i32) {
        self.unit_text(offset, boundary_type, unit_before)
    }

    fn get_text_after_offset(&self, offset: i32, boundary_type: u32) -> (String, i32, i32) {
        self.unit_text(offset, boundary_type, unit_after)
    }

    fn get_character_at_offset(&self, offset: i32) -> i32 {
        self.snapshot(|_, _, text| {
            text.chars()
                .nth(offset.max(0) as usize)
                .map(|ch| ch as i32)
                .unwrap_or(0)
        })
        .unwrap_or(0)
    }

    fn get_attribute_value(&self, _offset: i32, attribute_name: &str) -> String {
        if attribute_name == "lang" {
            system_locale()
        } else {
            String::new()
        }
    }

    /// The snapshot has no font runs; the whole value shares one run whose only
    /// attribute is the process language.
    fn get_attributes(&self, _offset: i32) -> (HashMap<String, String>, i32, i32) {
        (self.get_default_attributes(), 0, self.character_count())
    }

    fn get_default_attributes(&self) -> HashMap<String, String> {
        let mut attrs = HashMap::new();
        attrs.insert("lang".to_string(), system_locale());
        attrs
    }

    /// Character geometry is not in the snapshot (there is no text layout at
    /// this layer): every character reports the element's whole rectangle, so
    /// a magnifier can at least reveal the right region.
    fn get_character_extents(&self, offset: i32, coord_type: u32) -> (i32, i32, i32, i32) {
        self.snapshot(|tree, node, text| {
            if offset < 0 || offset as usize > char_count(text) {
                (0, 0, 0, 0)
            } else {
                extents_dip(tree, node.rect, coord_type)
            }
        })
        .unwrap_or((0, 0, 0, 0))
    }

    fn get_range_extents(
        &self,
        start_offset: i32,
        end_offset: i32,
        coord_type: u32,
    ) -> (i32, i32, i32, i32) {
        self.snapshot(|tree, node, text| {
            let count = char_count(text) as i32;
            if start_offset < 0 || end_offset < 0 || start_offset > count || end_offset > count {
                (0, 0, 0, 0)
            } else {
                extents_dip(tree, node.rect, coord_type)
            }
        })
        .unwrap_or((0, 0, 0, 0))
    }

    fn get_n_selections(&self) -> i32 {
        self.snapshot(|_, node, text| i32::from(selection_chars(node, text).is_some()))
            .unwrap_or(0)
    }

    fn get_selection(&self, selection_num: i32) -> (i32, i32) {
        if selection_num != 0 {
            return (-1, -1);
        }
        self.snapshot(|_, node, text| {
            selection_chars(node, text)
                .map(|(start, end)| (start as i32, end as i32))
                .unwrap_or((-1, -1))
        })
        .unwrap_or((-1, -1))
    }

    /// A single-selection element adds by replacing; the new range is queued
    /// as an ordinary `SetSelection`.
    fn add_selection(&self, start_offset: i32, end_offset: i32) -> bool {
        self.queue_selection(start_offset.max(0) as usize, end_offset.max(0) as usize)
    }

    fn remove_selection(&self, selection_num: i32) -> bool {
        if selection_num != 0 {
            return false;
        }
        let Some(has_selection) =
            self.snapshot(|_, node, text| selection_chars(node, text).is_some())
        else {
            return false;
        };
        if !has_selection {
            return false;
        }
        let caret = self
            .snapshot(|_, node, text| caret_chars(node, text))
            .unwrap_or(0);
        self.queue_selection(caret, caret)
    }

    fn set_selection(&self, selection_num: i32, start_offset: i32, end_offset: i32) -> bool {
        if selection_num != 0 {
            return false;
        }
        self.queue_selection(start_offset.max(0) as usize, end_offset.max(0) as usize)
    }

    fn scroll_substring_to(
        &self,
        _start_offset: i32,
        _end_offset: i32,
        _scroll_type: u32,
    ) -> bool {
        false
    }

    fn scroll_substring_to_point(
        &self,
        _start_offset: i32,
        _end_offset: i32,
        _coord_type: u32,
        _x: i32,
        _y: i32,
    ) -> bool {
        false
    }
}

/// One `org.a11y.atspi.Cache` item: `((so)(so)(so)iiassusau)`.
#[derive(Debug, serde::Serialize, zbus::zvariant::Type)]
struct CacheItem {
    object: (String, OwnedObjectPath),
    app: (String, OwnedObjectPath),
    parent: (String, OwnedObjectPath),
    index: i32,
    child_count: i32,
    interfaces: Vec<String>,
    name: String,
    role: u32,
    description: String,
    states: Vec<u32>,
}

fn cache_item(tree: &Tree, bus: &str, id: u64) -> Option<CacheItem> {
    let node = tree.node(id)?;
    let reference = |path: String| -> Option<(String, OwnedObjectPath)> {
        OwnedObjectPath::try_from(path)
            .ok()
            .map(|path| (bus.to_string(), path))
    };
    let app = reference(ROOT_PATH.to_string())?;
    let object = reference(Tree::path_of(id))?;
    let parent = match node.parent.and_then(|parent| tree.ids.get(parent).copied()) {
        Some(parent) => reference(Tree::path_of(parent))?,
        None => app.clone(),
    };
    Some(CacheItem {
        object,
        app,
        parent,
        index: tree.index_in_parent(id),
        child_count: node.children.len() as i32,
        interfaces: interfaces_of(node),
        name: node.name.clone(),
        role: role_of(node.role).0,
        description: node.description.clone().unwrap_or_default(),
        states: state_of(node),
    })
}

/// `org.a11y.atspi.Cache` on `/org/a11y/atspi/cache`. Clients that build the
/// tree in bulk query every object once and then follow the
/// `AddAccessible`/`RemoveAccessible` signals `refresh` emits.
struct CacheInterface {
    shared: Arc<Shared>,
}

#[interface(name = "org.a11y.atspi.Cache")]
impl CacheInterface {
    fn get_items(&self) -> Vec<CacheItem> {
        let Ok(tree) = self.shared.tree.lock() else {
            return Vec::new();
        };
        let bus = self.shared.bus_name();
        tree.ids
            .iter()
            .copied()
            .filter_map(|id| cache_item(&tree, &bus, id))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &'static str, role: A11yRole) -> A11yNode {
        A11yNode {
            id: WidgetId::new(name),
            role,
            child: None,
            name: name.to_string(),
            automation_id: None,
            description: None,
            value: None,
            enabled: true,
            focusable: true,
            focused: false,
            checked: None,
            selected: None,
            range: None,
            read_only: false,
            text_selection: None,
            rect: crate::Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            offscreen: false,
            expanded: None,
            scroll: None,
            grid_row: None,
            grid_column: None,
            grid: None,
            parent: None,
            children: Vec::new(),
        }
    }

    fn tree(nodes: Vec<A11yNode>) -> Tree {
        let mut tree = Tree {
            nodes,
            ids: Vec::new(),
            current: HashMap::new(),
            keys: HashMap::new(),
            next_id: 1,
            title: "Bamboo".into(),
            app_name: "App".into(),
            scale: 2.0,
            origin: (100.0, 50.0),
            size: (100.0, 50.0),
        };
        for (index, _node) in tree.nodes.iter().enumerate() {
            let id = index as u64 + 1;
            tree.ids.push(id);
            tree.current.insert(id, index);
        }
        tree
    }

    #[test]
    fn roles_and_states_follow_the_atspi_numbers() {
        assert_eq!(role_of(A11yRole::Button), (43, "push button"));
        assert_eq!(role_of(A11yRole::Heading), (83, "heading"));
        assert_eq!(role_of(A11yRole::TreeItem), (91, "tree item"));
        let mut button = node("button", A11yRole::Button);
        button.focused = true;
        button.checked = Some(true);
        button.selected = Some(false);
        let state = state_of(&button);
        let bits = (state[1] as u64) << 32 | state[0] as u64;
        for bit in [STATE_FOCUSED, STATE_FOCUSABLE, STATE_ENABLED, STATE_CHECKED] {
            assert_ne!(bits & (1 << bit), 0, "bit {bit} missing");
        }
        assert_eq!(bits & (1 << STATE_SELECTED), 0);
        button.checked = None;
        button.selected = Some(true);
        assert_eq!(primary_action(&button), A11yActionKind::Select);
    }

    #[test]
    fn extents_scale_and_offset_the_dip_rect() {
        let tree = tree(Vec::new());
        let rect = crate::Rect::from_xywh(10.0, 20.0, 30.0, 40.0);
        assert_eq!(extents_dip(&tree, rect, 0), (120, 90, 60, 80));
        assert_eq!(extents_dip(&tree, rect, 1), (20, 40, 60, 80));
        assert_eq!(root_extents(&tree, 0), (100, 50, 200, 100));
    }

    #[test]
    fn the_diff_reports_focus_name_and_state_changes() {
        let first = node("volume", A11yRole::Slider);
        let mut old = first.clone();
        old.focused = true;
        old.range = Some((0.0, 100.0, 40.0));
        let previous = vec![(1u64, old)];
        let mut new = first;
        new.name = "音量".into();
        new.range = Some((0.0, 100.0, 60.0));
        new.checked = Some(true);
        let mut tree = tree(vec![new]);
        tree.ids = vec![1];
        tree.current = HashMap::from([(1u64, 0usize)]);
        let events = diff(&previous, &tree);
        assert!(events.contains(&Emission::State {
            id: 1,
            kind: "focused",
            on: false
        }));
        assert!(events.contains(&Emission::Property {
            id: 1,
            kind: "accessible-name",
            text: "音量".into()
        }));
        assert!(events.contains(&Emission::Property {
            id: 1,
            kind: "accessible-value",
            text: "60".into()
        }));
        assert!(events.contains(&Emission::State {
            id: 1,
            kind: "checked",
            on: true
        }));
    }

    #[test]
    fn text_offsets_convert_between_bytes_and_characters() {
        assert_eq!(char_offset("héllo", 0), 0);
        assert_eq!(char_offset("héllo", 1), 1);
        // A byte offset inside a multibyte character clamps down.
        assert_eq!(char_offset("héllo", 2), 1);
        assert_eq!(char_offset("héllo", 3), 2);
        assert_eq!(char_offset("竹韵", 3), 1);
        assert_eq!(char_offset("竹韵", 99), 2);
        assert_eq!(byte_offset("héllo", 2), 3);
        assert_eq!(byte_offset("竹韵", 1), 3);
        assert_eq!(byte_offset("竹韵", 9), 6);
        assert_eq!(char_slice("héllo", 1, 3), "él");
        assert_eq!(char_slice("héllo", 0, -1), "héllo");
        assert_eq!(char_slice("héllo", 3, 1), "");
    }

    #[test]
    fn text_changes_keep_the_common_prefix_and_suffix() {
        assert_eq!(text_change("abc", "abXc"), (2, "", "X"));
        assert_eq!(text_change("abc", "ac"), (1, "b", ""));
        assert_eq!(text_change("竹韵", "竹音"), (3, "韵", "音"));
        assert_eq!(text_change("", "a"), (0, "", "a"));
    }

    #[test]
    fn boundary_spans_cover_chars_words_lines_and_sentences() {
        let text = "héllo wörld\nsecond line. One two!";
        let chars: Vec<char> = text.chars().collect();
        assert_eq!(unit_span(&chars, 1, BOUNDARY_CHAR), (1, 2));
        // The containing word; a caret on the space belongs to the space run
        // for WORD_START and to the word for WORD_END.
        assert_eq!(unit_span(&chars, 1, BOUNDARY_WORD_START), (0, 5));
        assert_eq!(unit_span(&chars, 5, BOUNDARY_WORD_START), (5, 6));
        assert_eq!(unit_span(&chars, 5, BOUNDARY_WORD_END), (0, 5));
        // Before/after skip the separator run.
        assert_eq!(unit_before(&chars, 6, BOUNDARY_WORD_START), (0, 5));
        assert_eq!(unit_after(&chars, 5, BOUNDARY_WORD_START), (6, 11));
        // Lines.
        assert_eq!(&text[14..], "second line. One two!");
        assert_eq!(unit_span(&chars, 12, BOUNDARY_LINE_START), (12, 33));
        assert_eq!(unit_before(&chars, 12, BOUNDARY_LINE_START), (0, 11));
        assert_eq!(unit_after(&chars, 1, BOUNDARY_LINE_START), (12, 33));
        // Sentences: a newline is not a sentence end, so the first sentence
        // runs up to and including "line. ".
        assert_eq!(unit_span(&chars, 30, BOUNDARY_SENTENCE_START), (25, 33));
        assert_eq!(unit_before(&chars, 30, BOUNDARY_SENTENCE_START), (0, 25));
        assert_eq!(unit_after(&chars, 12, BOUNDARY_SENTENCE_START), (25, 33));
        // A decimal point does not split a sentence.
        let decimal: Vec<char> = "Price 3.14 today.".chars().collect();
        assert_eq!(unit_span(&decimal, 7, BOUNDARY_SENTENCE_START), (0, 17));
    }

    #[test]
    fn text_roles_serve_the_text_interface() {
        let mut field = node("entry", A11yRole::TextField);
        field.value = Some("abc".into());
        assert!(interfaces_of(&field).contains(&TEXT.to_string()));
        let label = node("label", A11yRole::Text);
        assert!(interfaces_of(&label).contains(&TEXT.to_string()));
        assert!(!interfaces_of(&node("button", A11yRole::Button)).contains(&TEXT.to_string()));
        // A text field without a published value has no text to serve.
        assert!(!interfaces_of(&node("empty", A11yRole::TextField)).contains(&TEXT.to_string()));
    }

    #[test]
    fn the_diff_reports_text_caret_and_selection_changes() {
        let mut old = node("entry", A11yRole::TextField);
        old.value = Some("abc".into());
        old.text_selection = Some((0, 1));
        let previous = vec![(7u64, old)];
        let mut new = node("entry", A11yRole::TextField);
        new.value = Some("abXc".into());
        new.text_selection = Some((1, 2));
        let mut tree = tree(vec![new]);
        tree.ids = vec![7];
        tree.current = HashMap::from([(7u64, 0usize)]);
        let events = diff(&previous, &tree);
        assert!(events.contains(&Emission::TextChange {
            id: 7,
            insert: true,
            start: 2,
            length: 1,
            text: "X".into()
        }));
        assert!(events.contains(&Emission::Caret { id: 7, position: 2 }));
        assert!(events.contains(&Emission::Selection { id: 7 }));
    }

    #[test]
    fn cache_items_carry_the_wire_signature() {
        use zbus::zvariant::Type;
        assert_eq!(
            CacheItem::signature().to_string(),
            "((so)(so)(so)iiassusau)"
        );
    }

    /// Register against a mock registry on the session bus (the test points
    /// `AT_SPI_BUS_ADDRESS` at it), then query the served tree like a client.
    #[test]
    fn serves_the_tree_and_queues_actions() {
        use zbus::zvariant::OwnedValue;

        #[derive(Clone, Default)]
        struct MockRegistry {
            plugs: Arc<Mutex<Vec<String>>>,
        }

        #[interface(name = "org.a11y.atspi.Socket")]
        impl MockRegistry {
            #[zbus(name = "Embed")]
            fn embed(&self, plug: (String, OwnedObjectPath)) -> (String, OwnedObjectPath) {
                self.plugs.lock().unwrap().push(plug.0.clone());
                (plug.0, plug.1)
            }
        }

        let Ok(session) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else {
            return;
        };
        let registry = MockRegistry::default();
        let plugs = registry.plugs.clone();
        let server = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.name(REGISTRY))
            .and_then(|builder| builder.serve_at(ROOT_PATH, registry))
            .and_then(|builder| builder.build());
        let Ok(_server) = server else {
            // A real registry owns the name: skip instead of failing.
            return;
        };
        // SAFETY: this is the only reader of the variable in the crate, and
        // the test process owns its environment.
        unsafe {
            std::env::set_var("AT_SPI_BUS_ADDRESS", &session);
        }
        let (read, wake) = UnixStream::pair().expect("pipe");
        read.set_nonblocking(true).expect("nonblocking");
        wake.set_nonblocking(true).expect("nonblocking");
        let mut bus = A11yBus::start(wake, "App".into(), "Bamboo".into());
        assert!(bus.active());
        assert_eq!(plugs.lock().unwrap().len(), 1);
        let button = node("button", A11yRole::Button);
        let mut slider = node("volume", A11yRole::Slider);
        slider.range = Some((0.0, 100.0, 40.0));
        slider.rect = crate::Rect::from_xywh(10.0, 40.0, 60.0, 20.0);
        bus.refresh(
            vec![button, slider],
            2.0,
            (100.0, 50.0),
            (100.0, 50.0),
            "Bamboo".into(),
        );

        let name = bus.shared.bus_name();
        let client = zbus::blocking::Connection::session().expect("client");
        let root = "/org/a11y/atspi/accessible/root";
        let children = client
            .call_method(
                Some(name.as_str()),
                root,
                Some(ACCESSIBLE),
                "GetChildren",
                &(),
            )
            .expect("children");
        let children: Vec<(String, OwnedObjectPath)> =
            children.body().deserialize().expect("children body");
        assert_eq!(children.len(), 2);
        let (_, second) = &children[1];
        assert_eq!(second.as_str(), "/org/a11y/atspi/accessible/2");
        let role = client
            .call_method(
                Some(name.as_str()),
                second.as_str(),
                Some(ACCESSIBLE),
                "GetRole",
                &(),
            )
            .expect("role");
        assert_eq!(role.body().deserialize::<u32>().unwrap(), 51);
        let extents = client
            .call_method(
                Some(name.as_str()),
                second.as_str(),
                Some(COMPONENT),
                "GetExtents",
                &(0u32,),
            )
            .expect("extents");
        let (rect,): ((i32, i32, i32, i32),) = extents.body().deserialize().unwrap();
        assert_eq!(rect, (120, 130, 120, 40));
        let value = client
            .call_method(
                Some(name.as_str()),
                second.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(VALUE, "CurrentValue"),
            )
            .expect("value");
        let value: OwnedValue = value.body().deserialize().unwrap();
        let value: f64 = value.downcast_ref::<f64>().unwrap();
        assert_eq!(value, 40.0);
        client
            .call_method(
                Some(name.as_str()),
                children[0].1.as_str(),
                Some(ACTION),
                "DoAction",
                &(0i32,),
            )
            .expect("do action");
        let actions = bus.drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].kind, A11yActionKind::Invoke);
        assert_eq!(actions[0].id, WidgetId::new("button"));

        // A text field serves Text; character offsets address "héllo"
        // (é is two bytes, so the snapshot's byte selection (1, 3) selects
        // the one character é).
        let button = node("button", A11yRole::Button);
        let mut slider = node("volume", A11yRole::Slider);
        slider.range = Some((0.0, 100.0, 40.0));
        slider.rect = crate::Rect::from_xywh(10.0, 40.0, 60.0, 20.0);
        let mut field = node("entry", A11yRole::TextField);
        field.value = Some("héllo".into());
        field.text_selection = Some((1, 3));
        bus.refresh(
            vec![button, slider, field],
            2.0,
            (100.0, 50.0),
            (100.0, 50.0),
            "Bamboo".into(),
        );
        let children = client
            .call_method(
                Some(name.as_str()),
                root,
                Some(ACCESSIBLE),
                "GetChildren",
                &(),
            )
            .expect("children");
        let children: Vec<(String, OwnedObjectPath)> =
            children.body().deserialize().expect("children body");
        assert_eq!(children.len(), 3);
        let field_path = children[2].1.as_str();
        let interfaces = client
            .call_method(
                Some(name.as_str()),
                field_path,
                Some(ACCESSIBLE),
                "GetInterfaces",
                &(),
            )
            .expect("interfaces");
        let interfaces: Vec<String> = interfaces.body().deserialize().unwrap();
        assert!(interfaces.iter().any(|interface| interface == TEXT));
        let count = client
            .call_method(
                Some(name.as_str()),
                field_path,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(TEXT, "CharacterCount"),
            )
            .expect("character count");
        let count: OwnedValue = count.body().deserialize().unwrap();
        assert_eq!(count.downcast_ref::<i32>().unwrap(), 5);
        let string = client
            .call_method(
                Some(name.as_str()),
                field_path,
                Some(TEXT),
                "GetString",
                &(0i32, 5i32),
            )
            .expect("get string");
        assert_eq!(string.body().deserialize::<String>().unwrap(), "héllo");
        let at = client
            .call_method(
                Some(name.as_str()),
                field_path,
                Some(TEXT),
                "GetTextAtOffset",
                &(1i32, BOUNDARY_CHAR),
            )
            .expect("text at offset");
        let (text, start, end): (String, i32, i32) = at.body().deserialize().unwrap();
        assert_eq!((text.as_str(), start, end), ("é", 1, 2));
        let selections = client
            .call_method(
                Some(name.as_str()),
                field_path,
                Some(TEXT),
                "GetNSelections",
                &(),
            )
            .expect("selections");
        assert_eq!(selections.body().deserialize::<i32>().unwrap(), 1);
        let selection = client
            .call_method(
                Some(name.as_str()),
                field_path,
                Some(TEXT),
                "GetSelection",
                &(0i32,),
            )
            .expect("selection");
        let (start, end): (i32, i32) = selection.body().deserialize().unwrap();
        assert_eq!((start, end), (1, 2));
        let moved = client
            .call_method(
                Some(name.as_str()),
                field_path,
                Some(TEXT),
                "SetCaretOffset",
                &(2i32,),
            )
            .expect("set caret");
        assert!(moved.body().deserialize::<bool>().unwrap());
        let actions = bus.drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0].kind,
            A11yActionKind::SetTextSelection { start: 2, end: 2 }
        );
        assert_eq!(actions[0].id, WidgetId::new("entry"));

        // The cache lists every object in the standard item shape.
        #[derive(serde::Deserialize, zbus::zvariant::Type)]
        struct WireItem {
            object: (String, OwnedObjectPath),
            app: (String, OwnedObjectPath),
            parent: (String, OwnedObjectPath),
            index: i32,
            child_count: i32,
            interfaces: Vec<String>,
            name: String,
            role: u32,
            description: String,
            states: Vec<u32>,
        }
        let items = client
            .call_method(
                Some(name.as_str()),
                CACHE_PATH,
                Some(CACHE),
                "GetItems",
                &(),
            )
            .expect("cache items");
        assert_eq!(
            items.body().signature().expect("cache signature").to_string(),
            "a((so)(so)(so)iiassusau)"
        );
        let items: Vec<WireItem> = items.body().deserialize().expect("cache body");
        assert_eq!(items.len(), 3);
        let entry = items
            .iter()
            .find(|item| item.name == "entry")
            .expect("text item");
        assert_eq!(entry.role, 79);
        assert_eq!(entry.index, 2);
        assert_eq!(entry.object.0, name);
        assert_eq!(entry.object.1.as_str(), "/org/a11y/atspi/accessible/3");
        assert_eq!(entry.app.1.as_str(), ROOT_PATH);
        assert_eq!(entry.parent.0, name);
        assert_eq!(entry.parent.1.as_str(), root);
        assert_eq!(entry.child_count, 0);
        assert!(entry.description.is_empty());
        assert!(entry.interfaces.iter().any(|interface| interface == TEXT));
        assert!(entry.states.iter().any(|bits| *bits != 0));
    }

    #[test]
    fn node_attributes_expose_the_toolkit_and_id() {
        let mut item = node("row", A11yRole::ListItem);
        item.child = Some(2);
        item.automation_id = Some("row-2".into());
        let attrs = node_attributes(&item);
        assert_eq!(
            attrs.get("toolkit").map(String::as_str),
            Some("bamboo-native-ui")
        );
        assert_eq!(
            attrs.get("accessible-id").map(String::as_str),
            Some("row-2")
        );
        assert_eq!(attrs.get("child-index").map(String::as_str), Some("2"));
        assert!(!attrs.contains_key("read-only"));
    }

    #[test]
    fn rows_and_tree_items_carry_membership_relations() {
        let parent = node("list", A11yRole::List);
        let mut row = node("row", A11yRole::ListItem);
        row.child = Some(0);
        row.parent = Some(0);
        let list_tree = tree(vec![parent, row]);
        let relations = node_relations(&list_tree, &list_tree.nodes[1], "org.test");
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].0, RELATION_MEMBER_OF);
        assert_eq!(relations[0].1[0].0, "org.test");

        let parent = node("tree", A11yRole::Tree);
        let mut item = node("item", A11yRole::TreeItem);
        item.parent = Some(0);
        let item_tree = tree(vec![parent, item]);
        let relations = node_relations(&item_tree, &item_tree.nodes[1], "bus");
        assert_eq!(relations[0].0, RELATION_NODE_CHILD_OF);

        let lone = node("button", A11yRole::Button);
        let lone_tree = tree(vec![lone]);
        assert!(node_relations(&lone_tree, &lone_tree.nodes[0], "bus").is_empty());
    }

    #[test]
    fn the_system_locale_is_never_empty() {
        assert!(!system_locale().is_empty());
    }
}
