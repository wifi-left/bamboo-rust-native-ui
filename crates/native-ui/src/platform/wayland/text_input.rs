// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Protocol-neutral text-input state shared by the `zwp_text_input_v3` and
//! `zwp_text_input_v1` adapters (P5k stage 4).
//!
//! The two Wayland text-input protocols deliver the same information in
//! different shapes: v3 double-buffers `preedit_string`/`commit_string`/
//! `delete_surrounding_text` and applies them together on `done`, while v1
//! applies each event as it arrives and expresses deletion as one
//! `(index, length)` pair in bytes. This module owns the conversion to the
//! host's character-offset editing model, so both adapters only translate
//! protocol events into calls on [`TextInputState`].
//!
//! Offsets on the wire are UTF-8 **bytes**; the Ui edits by **characters**.
//! [`TextInputState`] also keeps the surrounding text it last sent so a byte
//! length can be turned into a character count without touching the widget.

/// One editing operation the input method asked for, in application order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TextInputRequest {
    /// Replace the composition with `text`; `cursor` is a character offset.
    Preedit { text: String, cursor: usize },
    /// Remove `count` characters starting `offset` characters from the caret.
    Delete { offset: i32, count: usize },
    /// Insert committed text at the caret.
    Commit { text: String },
}

/// The protocol's surrounding-text ceiling (the Wayland message size; the v3
/// spec names 4000 bytes).
const MAX_SURROUNDING: usize = 4000;

/// The last surrounding text sent and the v3 state buffered until `done`.
#[derive(Default)]
pub(super) struct TextInputState {
    /// The surface owns text-input focus (`enter` arrived, `leave` not yet).
    focused: bool,
    /// Surrounding text as last reported by the Ui (UTF-8).
    text: String,
    /// Caret and selection anchor in **bytes** into `text`.
    cursor: usize,
    anchor: usize,
    /// v3: state buffered until the following `done`.
    pending: Option<Pending>,
    /// v1: the `preedit_cursor` that applies to the next preedit string.
    preedit_cursor: Option<i32>,
    /// A stale v3 done still applies edits, but must not publish new state.
    defer_updates: bool,
}

#[derive(Default)]
struct Pending {
    preedit: Option<(String, i32)>,
    commit: Option<String>,
    delete: Option<(u32, u32)>,
}

fn floor_boundary(text: &str, byte: usize) -> usize {
    let mut index = byte.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_boundary(text: &str, byte: usize) -> usize {
    let mut index = byte.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

/// The character index of a byte offset (a byte inside a character rounds
/// down to the character's first byte).
fn char_index(text: &str, byte: usize) -> usize {
    text[..floor_boundary(text, byte)].chars().count()
}

impl TextInputState {
    /// The surface gained text-input focus.
    pub(super) fn enter(&mut self) {
        self.focused = true;
    }

    /// The surface lost text-input focus. Any partially buffered v3 state is
    /// dropped; the caller clears the visible composition.
    pub(super) fn leave(&mut self) -> bool {
        let was = self.focused;
        self.focused = false;
        self.reset_pending();
        was
    }

    pub(super) fn reset_pending(&mut self) {
        self.defer_updates = false;
        self.pending = None;
        self.preedit_cursor = None;
    }

    pub(super) fn focused(&self) -> bool {
        self.focused
    }

    /// Store the Ui's surrounding text and the caret/anchor character offsets.
    pub(super) fn set_surrounding(&mut self, text: &str, cursor: usize, anchor: usize) {
        self.text.clear();
        self.text.push_str(text);
        self.cursor = char_to_byte(&self.text, cursor);
        self.anchor = char_to_byte(&self.text, anchor);
    }

    /// The surrounding text to send with the next state commit, clipped to
    /// `MAX_SURROUNDING` bytes around the caret. Cursor and anchor are byte
    /// offsets into the returned text.
    pub(super) fn wire_surrounding(&self) -> (String, i32, i32) {
        if self.text.len() <= MAX_SURROUNDING {
            return (
                self.text.clone(),
                self.cursor.min(i32::MAX as usize) as i32,
                self.anchor.min(i32::MAX as usize) as i32,
            );
        }
        let mut start = floor_boundary(
            &self.text,
            self.cursor.saturating_sub(MAX_SURROUNDING / 2),
        );
        let mut end = ceil_boundary(&self.text, start.saturating_add(MAX_SURROUNDING));
        if end - start > MAX_SURROUNDING {
            end = floor_boundary(&self.text, start + MAX_SURROUNDING);
        }
        if end - start < MAX_SURROUNDING && end == self.text.len() {
            // Near the end: grow backwards so the window still holds a full
            // message's worth where possible. Round up so the window never
            // exceeds the byte limit.
            start = ceil_boundary(&self.text, end.saturating_sub(MAX_SURROUNDING));
        }
        if end < start {
            end = start;
        }
        let cursor = self.cursor.clamp(start, end) - start;
        let anchor = self.anchor.clamp(start, end) - start;
        (self.text[start..end].to_string(), cursor as i32, anchor as i32)
    }

    // ── zwp_text_input_v3 ────────────────────────────────────────────────

    pub(super) fn v3_preedit(&mut self, text: Option<String>, cursor_begin: i32) {
        self.pending
            .get_or_insert_with(Pending::default)
            .preedit = Some((text.unwrap_or_default(), cursor_begin));
    }

    pub(super) fn v3_commit(&mut self, text: Option<String>) {
        self.pending
            .get_or_insert_with(Pending::default)
            .commit = Some(text.unwrap_or_default());
    }

    pub(super) fn v3_delete(&mut self, before_length: u32, after_length: u32) {
        self.pending.get_or_insert_with(Pending::default).delete = Some((before_length, after_length));
    }

    /// Apply the state buffered since the last `done`, in the order the spec
    /// names: clear the old composition, delete surrounding text, insert the
    /// commit string, then set the new composition.
    pub(super) fn v3_done(&mut self, serial: u32, commits: u32) -> Vec<TextInputRequest> {
        // The serial acknowledges our commits, not the number of IME edits.
        // Multiple batches can share it, including the initial serial zero.
        self.defer_updates = serial != commits;
        let Some(pending) = self.pending.take() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let replaces_composition = pending.commit.is_some()
            || pending
                .preedit
                .as_ref()
                .is_some_and(|(text, _)| !text.is_empty());
        if let Some((before, after)) = pending.delete {
            if !replaces_composition {
                out.push(TextInputRequest::Preedit {
                    text: String::new(),
                    cursor: 0,
                });
            }
            let (before, after) = self.delete_counts(before, after);
            if before > 0 {
                out.push(TextInputRequest::Delete {
                    offset: -(before as i32),
                    count: before,
                });
            }
            if after > 0 {
                out.push(TextInputRequest::Delete {
                    offset: 0,
                    count: after,
                });
            }
        }
        if let Some(text) = pending.commit {
            out.push(TextInputRequest::Commit { text });
        }
        if let Some((text, cursor_begin)) = pending.preedit {
            let cursor = if cursor_begin < 0 {
                0
            } else {
                char_index(&text, cursor_begin as usize)
            };
            out.push(TextInputRequest::Preedit { text, cursor });
        }
        out
    }

    pub(super) fn defer_updates(&self) -> bool {
        self.defer_updates
    }

    /// Character counts for the byte lengths `delete_surrounding_text` names.
    fn delete_counts(&self, before: u32, after: u32) -> (usize, usize) {
        let cursor = floor_boundary(&self.text, self.cursor);
        let before_start = floor_boundary(&self.text, cursor.saturating_sub(before as usize));
        let before_chars = self.text[before_start..cursor].chars().count();
        let after_start = ceil_boundary(&self.text, cursor);
        let after_end = ceil_boundary(&self.text, after_start.saturating_add(after as usize));
        let after_chars = self.text[after_start..after_end].chars().count();
        (before_chars, after_chars)
    }

    // ── zwp_text_input_v1 ────────────────────────────────────────────────

    /// The `preedit_cursor` that applies to the next v1 preedit string.
    pub(super) fn v1_preedit_cursor(&mut self, index: i32) {
        self.preedit_cursor = Some(index);
    }

    /// A v1 preedit string. The protocol's `commit` argument replaces the
    /// composition when the input is reset; it is applied before the new
    /// preedit.
    pub(super) fn v1_preedit(&mut self, text: String, commit: String) -> Vec<TextInputRequest> {
        let mut out = Vec::new();
        if !commit.is_empty() {
            out.push(TextInputRequest::Commit { text: commit });
        }
        let cursor = match self.preedit_cursor.take() {
            Some(index) if index >= 0 => char_index(&text, index as usize),
            _ => 0,
        };
        out.push(TextInputRequest::Preedit { text, cursor });
        out
    }

    pub(super) fn v1_commit(&mut self, text: String) -> Vec<TextInputRequest> {
        self.preedit_cursor = None;
        if text.is_empty() {
            Vec::new()
        } else {
            vec![TextInputRequest::Commit { text }]
        }
    }

    /// A v1 `delete_surrounding_text`: `index` is a signed byte offset from
    /// the caret, `length` the byte count.
    pub(super) fn v1_delete(&mut self, index: i32, length: u32) -> Vec<TextInputRequest> {
        let cursor = floor_boundary(&self.text, self.cursor);
        let start = (cursor as i64 + index as i64).clamp(0, self.text.len() as i64) as usize;
        let start = floor_boundary(&self.text, start);
        let stop = ceil_boundary(&self.text, start.saturating_add(length as usize));
        if stop <= start {
            return Vec::new();
        }
        let offset = if start < cursor {
            -(self.text[start..cursor].chars().count() as i32)
        } else {
            self.text[cursor..start].chars().count() as i32
        };
        let count = self.text[start..stop].chars().count();
        vec![TextInputRequest::Delete { offset, count }]
    }
}

/// The byte offset of a character offset (the end of the text when out of
/// range, clamped to a character boundary).
fn char_to_byte(text: &str, chars: usize) -> usize {
    match text.char_indices().nth(chars) {
        Some((byte, _)) => byte,
        None => text.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preedit(text: &str, cursor: usize) -> TextInputRequest {
        TextInputRequest::Preedit {
            text: text.to_string(),
            cursor,
        }
    }

    fn delete(offset: i32, count: usize) -> TextInputRequest {
        TextInputRequest::Delete { offset, count }
    }

    fn commit(text: &str) -> TextInputRequest {
        TextInputRequest::Commit {
            text: text.to_string(),
        }
    }

    #[test]
    fn v3_preedit_applies_after_done() {
        let mut state = TextInputState::default();
        state.enter();
        state.v3_preedit(Some("にほ".to_string()), 3);
        assert_eq!(state.v3_done(1, 1), vec![preedit("にほ", 1)]);
        assert!(!state.defer_updates());
    }

    #[test]
    fn v3_repeated_serial_applies_each_batch_once() {
        let mut state = TextInputState::default();
        state.v3_preedit(Some("zhu".into()), 3);
        assert_eq!(state.v3_done(1, 1), vec![preedit("zhu", 3)]);
        for text in ["竹", "子"] {
            state.v3_commit(Some(text.into()));
            assert_eq!(state.v3_done(1, 1), vec![commit(text)]);
        }
        assert!(state.v3_done(1, 1).is_empty());
    }

    #[test]
    fn v3_stale_serial_defers_updates_without_losing_text() {
        let mut state = TextInputState::default();
        state.v3_commit(Some("竹".into()));
        assert_eq!(state.v3_done(0, 1), vec![commit("竹")]);
        assert!(state.defer_updates());
        assert!(state.v3_done(1, 1).is_empty());
        assert!(!state.defer_updates());
        state.v3_done(1, 2);
        state.leave();
        assert!(!state.defer_updates());
    }

    #[test]
    fn v3_hidden_preedit_cursor_is_zero() {
        let mut state = TextInputState::default();
        state.v3_preedit(Some("abc".to_string()), -1);
        assert_eq!(state.v3_done(1, 1), vec![preedit("abc", 0)]);
    }

    #[test]
    fn v3_commit_and_preedit_apply_in_protocol_order() {
        let mut state = TextInputState::default();
        state.v3_commit(Some("日".to_string()));
        state.v3_preedit(Some("にほ".to_string()), 0);
        assert_eq!(
            state.v3_done(1, 1),
            vec![commit("日"), preedit("にほ", 0)]
        );
    }

    #[test]
    fn v3_delete_converts_bytes_to_characters_around_the_caret() {
        let mut state = TextInputState::default();
        // "aé日x": a=1, é=2, 日=3, x=1 byte; the caret sits after 日.
        state.set_surrounding("aé日x", 3, 3);
        state.v3_delete(3, 1);
        assert_eq!(
            state.v3_done(1, 1),
            vec![preedit("", 0), delete(-1, 1), delete(0, 1)]
        );
    }

    #[test]
    fn v3_delete_is_skipped_without_a_composition_to_clear() {
        let mut state = TextInputState::default();
        state.set_surrounding("hello", 5, 5);
        state.v3_delete(2, 0);
        assert_eq!(state.v3_done(1, 1), vec![preedit("", 0), delete(-2, 2)]);
    }

    #[test]
    fn v3_delete_before_a_commit_keeps_the_order() {
        let mut state = TextInputState::default();
        state.set_surrounding("hello", 5, 5);
        state.v3_delete(2, 0);
        state.v3_commit(Some("X".to_string()));
        // A commit replaces the composition, so no explicit clear is emitted.
        assert_eq!(
            state.v3_done(1, 1),
            vec![delete(-2, 2), commit("X")]
        );
    }

    #[test]
    fn v1_preedit_cursor_is_a_byte_offset() {
        let mut state = TextInputState::default();
        state.v1_preedit_cursor(3);
        assert_eq!(
            state.v1_preedit("にほ".to_string(), String::new()),
            vec![preedit("にほ", 1)]
        );
    }

    #[test]
    fn v1_preedit_commit_replaces_the_composition() {
        let mut state = TextInputState::default();
        assert_eq!(
            state.v1_preedit("abc".to_string(), "XYZ".to_string()),
            vec![commit("XYZ"), preedit("abc", 0)]
        );
    }

    #[test]
    fn v1_delete_with_a_negative_index_removes_before_the_caret() {
        let mut state = TextInputState::default();
        state.set_surrounding("hello", 5, 5);
        assert_eq!(state.v1_delete(-2, 2), vec![delete(-2, 2)]);
    }

    #[test]
    fn v1_delete_forward_uses_a_positive_offset() {
        let mut state = TextInputState::default();
        state.set_surrounding("hello", 2, 2);
        assert_eq!(state.v1_delete(1, 2), vec![delete(1, 2)]);
    }

    #[test]
    fn v1_delete_clamps_at_the_edges() {
        let mut state = TextInputState::default();
        state.set_surrounding("hello", 1, 1);
        assert_eq!(state.v1_delete(-5, 3), vec![delete(-1, 3)]);
        assert_eq!(state.v1_delete(0, 50), vec![delete(0, 4)]);
        assert_eq!(state.v1_delete(50, 4), Vec::<TextInputRequest>::new());
    }

    #[test]
    fn leave_drops_buffered_state() {
        let mut state = TextInputState::default();
        state.enter();
        assert!(state.focused());
        state.v3_preedit(Some("abc".to_string()), 0);
        assert!(state.leave());
        assert!(!state.focused());
        assert!(state.v3_done(1, 1).is_empty());
    }

    #[test]
    fn surrounding_is_clipped_to_the_message_limit() {
        let text = "日".repeat(2000); // 6000 bytes
        let mut state = TextInputState::default();
        state.set_surrounding(&text, 1500, 1500);
        let (wire, cursor, anchor) = state.wire_surrounding();
        assert!(wire.len() <= MAX_SURROUNDING);
        assert!(wire.is_char_boundary(cursor as usize));
        assert!(wire.is_char_boundary(anchor as usize));
        assert!(wire[cursor as usize..].chars().count() >= 499);
    }

    #[test]
    fn short_surrounding_is_sent_verbatim() {
        let mut state = TextInputState::default();
        state.set_surrounding("café", 4, 4);
        let (wire, cursor, anchor) = state.wire_surrounding();
        assert_eq!(wire, "café");
        assert_eq!(cursor, 5); // é is two bytes
        assert_eq!(anchor, 5);
    }

    #[test]
    fn byte_offsets_inside_a_character_round_down() {
        // é starts at byte 1 and occupies 1..3; byte 2 is inside it.
        let mut state = TextInputState::default();
        state.set_surrounding("aé", 2, 2); // two characters, byte 3
        state.set_surrounding("aé", 1, 1);
        let (_, cursor, _) = state.wire_surrounding();
        assert_eq!(cursor, 1);
        state.set_surrounding("aé", 2, 2);
        let (_, cursor, _) = state.wire_surrounding();
        assert_eq!(cursor, 3);
    }
}
