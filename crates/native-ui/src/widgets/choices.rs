// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Horizontal step navigation and multi-select filter tags.

use crate::a11y::{A11yChild, A11yInfo, A11yRole};
use crate::backend::{TextAlign, TextOverflow};
use crate::event::KeyCode;
use crate::geometry::{Point, Rect};
use crate::props::ContentCaps;
use crate::skin::SkinElement;
use crate::widget::{TextStyleRole, Widget, WidgetId, WidgetInput, WidgetPaint, WidgetState};

use super::Segmented;

/// Numbered steps connected by a progress line. The current step is zero-based.
/// Previous steps show a check. Left/Right, Home and End skip disabled steps.
pub struct Steps<M> {
    strip: Segmented<M>,
}

impl<M: 'static> Steps<M> {
    pub fn new(
        id: &'static str,
        labels: &[&str],
        current: usize,
        on_select: impl Fn(usize) -> M + 'static,
    ) -> Self {
        let mut strip = Segmented::new(
            id,
            &[],
            current.min(labels.len().saturating_sub(1)),
            on_select,
        );
        strip.set_options(labels.iter().map(|s| s.to_string()).collect());
        strip.set_rect(Rect::from_xywh(0.0, 0.0, 360.0, 56.0));
        Self { strip }
    }

    pub fn current(&self) -> Option<usize> {
        self.strip.focus_item()
    }

    pub fn labels(&self) -> &[String] {
        self.strip.options()
    }

    pub fn set_labels(&mut self, labels: Vec<String>) -> bool {
        self.strip.set_options(labels)
    }

    /// Programmatic updates are silent, including updates to disabled steps.
    pub fn set_current(&mut self, index: usize) -> bool {
        if index >= self.labels().len() || self.current() == Some(index) {
            return false;
        }
        self.strip.set_selected(index);
        true
    }

    pub fn set_step_disabled(&mut self, index: usize, disabled: bool) -> bool {
        self.strip.set_option_disabled(index, disabled)
    }
}

fn horizontal_key(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End
    )
}

impl<M: 'static> Widget<M> for Steps<M> {
    fn id(&self) -> WidgetId {
        self.strip.id()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn rect(&self) -> Rect {
        self.strip.rect()
    }
    fn set_rect(&mut self, rect: Rect) {
        self.strip.set_rect(rect);
    }
    fn preferred_height(&self, _: f32) -> f32 {
        56.0
    }
    fn enabled(&self) -> bool {
        self.strip.enabled()
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.strip.set_enabled(enabled);
    }
    fn focusable(&self) -> bool {
        !self.labels().is_empty()
    }
    fn content_caps(&self) -> ContentCaps {
        ContentCaps::SELECTION
    }
    fn set_selected(&mut self, index: usize) {
        self.set_current(index.min(self.labels().len().saturating_sub(1)));
    }
    fn skin_children(&self) -> &'static [&'static str] {
        self.strip.skin_children()
    }
    fn validate_skin_children(&self, children: &[SkinElement]) -> bool {
        self.strip.validate_skin_children(children)
    }
    fn apply_skin_children(&mut self, children: &[SkinElement]) {
        self.strip.apply_skin_children(children);
    }
    fn owns_navigation_key(&self, key: KeyCode) -> bool {
        horizontal_key(key)
    }
    fn repaint_on_move(&self) -> bool {
        true
    }
    fn repaint_on_move_at(&self, pos: Point) -> bool {
        self.strip.repaint_on_move_at(pos)
    }
    fn take_repaint_hint(&mut self) -> Option<Rect> {
        self.strip.take_repaint_hint()
    }
    fn child_at(&self, pos: Point) -> Option<usize> {
        self.strip.child_at(pos)
    }
    fn tooltip_rect(&self) -> Rect {
        self.strip.tooltip_rect()
    }
    fn focus_item(&self) -> Option<usize> {
        self.current()
    }
    fn a11y(&self) -> Option<A11yInfo> {
        self.strip.a11y()
    }
    fn a11y_select_child(&mut self, index: usize) -> Option<M> {
        self.strip.a11y_select_child(index)
    }
    fn input(&mut self, input: WidgetInput) -> Option<M> {
        self.strip.input(input)
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        let Some(current) = self.current() else {
            return;
        };
        let rect = self.rect();
        if rect.is_empty() {
            return;
        }
        let pal = ctx.palette;
        let width = rect.width() / self.labels().len() as f32;
        let show_labels = rect.height() >= 40.0;
        let size = 24.0_f32.min(width * 0.8).min(rect.height() * 0.8);
        let y = if show_labels {
            rect.top + size * 0.5 + 2.0
        } else {
            rect.center().y
        };
        ctx.canvas.push_clip(rect);
        for (index, label) in self.labels().iter().enumerate() {
            let x = rect.left + (index as f32 + 0.5) * width;
            if index > 0 {
                let line = Rect::new(x - width + size * 0.5, y - 1.0, x - size * 0.5, y + 1.0);
                ctx.canvas.fill_rect(
                    line,
                    if state.enabled && index <= current {
                        pal.accent
                    } else {
                        pal.divider
                    },
                );
            }
            let dot = Rect::from_xywh(x - size * 0.5, y - size * 0.5, size, size);
            let enabled = state.enabled && self.strip.option_enabled(index);
            let hover = self.strip.hovered() == Some(index);
            let (fill, ink) = if !enabled {
                (pal.button_disabled, pal.text_disabled)
            } else if index <= current {
                (
                    if hover {
                        pal.button_active_hover
                    } else {
                        pal.accent
                    },
                    pal.accent_text,
                )
            } else {
                (if hover { pal.row_hover } else { pal.panel }, pal.muted)
            };
            ctx.canvas.fill_circle(dot, fill);
            if size >= 14.0 {
                let mark = if index < current {
                    "✓".to_owned()
                } else {
                    (index + 1).to_string()
                };
                ctx.text(dot, &mark, TextStyleRole::Small, TextAlign::Center, ink);
            }
            if show_labels {
                let area = Rect::new(
                    x - width * 0.5,
                    dot.bottom + 2.0,
                    x + width * 0.5,
                    rect.bottom,
                );
                let color = if !enabled {
                    pal.text_disabled
                } else if index == current {
                    pal.accent
                } else {
                    pal.text
                };
                ctx.text_overflow(
                    area,
                    label,
                    TextStyleRole::Small,
                    TextAlign::Center,
                    color,
                    TextOverflow::Ellipsis,
                );
            }
        }
        ctx.canvas.pop_clip();
    }
}

/// A row of independently selectable pill-shaped tags. Navigation moves a
/// cursor. Space, Enter or a click toggles the tag without clearing the rest.
pub struct TagGroup<M> {
    // The strip tracks the keyboard cursor, independently of checked tags.
    strip: Segmented<usize>,
    checked: Vec<bool>,
    on_change: Box<dyn Fn(Vec<usize>) -> M>,
}

impl<M> TagGroup<M> {
    pub fn new(
        id: &'static str,
        labels: &[&str],
        on_change: impl Fn(Vec<usize>) -> M + 'static,
    ) -> Self {
        let mut strip = Segmented::new(id, &[], 0, |index| index);
        strip.set_options(labels.iter().map(|s| s.to_string()).collect());
        Self {
            strip,
            checked: vec![false; labels.len()],
            on_change: Box::new(on_change),
        }
    }

    pub fn labels(&self) -> &[String] {
        self.strip.options()
    }

    /// Replace the tags and clear the previous selection when labels change.
    pub fn set_labels(&mut self, labels: Vec<String>) -> bool {
        if !self.strip.set_options(labels) {
            return false;
        }
        self.checked = vec![false; self.labels().len()];
        true
    }

    pub fn checked(mut self, indexes: &[usize]) -> Self {
        self.set_selection(indexes);
        self
    }

    pub fn selected(&self) -> Vec<usize> {
        self.checked
            .iter()
            .enumerate()
            .filter_map(|(index, &on)| on.then_some(index))
            .collect()
    }

    /// Replace the selection silently. Unknown and repeated indices are ignored.
    pub fn set_selection(&mut self, indexes: &[usize]) -> bool {
        let mut next = vec![false; self.checked.len()];
        for &index in indexes {
            if let Some(slot) = next.get_mut(index) {
                *slot = true;
            }
        }
        if self.checked == next {
            return false;
        }
        self.checked = next;
        true
    }

    pub fn set_tag_disabled(&mut self, index: usize, disabled: bool) -> bool {
        self.strip.set_option_disabled(index, disabled)
    }

    fn toggle(&mut self, index: usize) -> Option<M> {
        if !self.strip.enabled() || !self.strip.option_enabled(index) {
            return None;
        }
        self.strip.set_selected(index);
        self.checked[index] = !self.checked[index];
        Some((self.on_change)(self.selected()))
    }

    fn tag_rect(&self, index: usize) -> Rect {
        let rect = self.strip.rect();
        let width = rect.width() / self.checked.len().max(1) as f32;
        let left = rect.left + index as f32 * width;
        Rect::from_xywh(left, rect.top, width, rect.height()).inset(3.0_f32.min(width * 0.1), 0.0)
    }

    fn tag_at(&self, pos: Point) -> Option<usize> {
        self.strip
            .child_at(pos)
            .filter(|&index| self.tag_rect(index).contains_point(pos))
    }
}

impl<M: 'static> Widget<M> for TagGroup<M> {
    fn id(&self) -> WidgetId {
        self.strip.id()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn rect(&self) -> Rect {
        self.strip.rect()
    }
    fn set_rect(&mut self, rect: Rect) {
        self.strip.set_rect(rect);
    }
    fn preferred_height(&self, _: f32) -> f32 {
        32.0
    }
    fn enabled(&self) -> bool {
        self.strip.enabled()
    }
    fn set_enabled(&mut self, enabled: bool) {
        self.strip.set_enabled(enabled);
    }
    fn focusable(&self) -> bool {
        !self.checked.is_empty()
    }
    fn skin_children(&self) -> &'static [&'static str] {
        &["option"]
    }
    fn validate_skin_children(&self, children: &[SkinElement]) -> bool {
        children.iter().all(|child| {
            child.name == "option"
                && child.attrs_are(&["label", "checked", "disabled"])
                && child.attr("label").is_some_and(|s| !s.trim().is_empty())
                && child.attr_bool_ok("checked")
                && child.attr_bool_ok("disabled")
                && child.children.is_empty()
        })
    }
    fn apply_skin_children(&mut self, children: &[SkinElement]) {
        self.set_labels(
            children
                .iter()
                .map(|c| c.attr("label").unwrap_or_default().to_string())
                .collect(),
        );
        for (index, child) in children.iter().enumerate() {
            self.checked[index] = child.attr_bool("checked").unwrap_or(false);
            self.set_tag_disabled(index, child.attr_bool("disabled").unwrap_or(false));
        }
    }
    fn owns_navigation_key(&self, key: KeyCode) -> bool {
        horizontal_key(key)
    }
    fn repaint_on_move(&self) -> bool {
        true
    }
    fn repaint_on_move_at(&self, pos: Point) -> bool {
        self.tag_at(pos).filter(|&i| self.strip.option_enabled(i)) != self.strip.hovered()
    }
    fn take_repaint_hint(&mut self) -> Option<Rect> {
        self.strip.take_repaint_hint()
    }
    fn child_at(&self, pos: Point) -> Option<usize> {
        self.tag_at(pos)
    }
    fn focus_item(&self) -> Option<usize> {
        self.strip.focus_item()
    }
    fn tooltip_rect(&self) -> Rect {
        self.strip.tooltip_rect()
    }

    fn input(&mut self, input: WidgetInput) -> Option<M> {
        if !self.enabled() {
            return None;
        }
        match input {
            WidgetInput::ClickAt(pos) => self.toggle(self.tag_at(pos)?),
            WidgetInput::Activate => self.toggle(self.focus_item()?),
            WidgetInput::Key(key) if matches!(key.code, KeyCode::Enter | KeyCode::Space) => {
                self.toggle(self.focus_item()?)
            }
            WidgetInput::HoverAt(pos) if self.tag_at(pos).is_none() => {
                self.strip.input(WidgetInput::HoverLeave);
                None
            }
            _ => {
                self.strip.input(input);
                None
            }
        }
    }

    fn a11y(&self) -> Option<A11yInfo> {
        let children = self
            .labels()
            .iter()
            .enumerate()
            .map(|(i, label)| {
                A11yChild::new(i, label.as_str(), self.tag_rect(i))
                    .enabled(self.enabled() && self.strip.option_enabled(i))
                    .selected(self.checked[i])
            })
            .collect();
        let value = self
            .labels()
            .iter()
            .zip(&self.checked)
            .filter_map(|(label, &checked)| checked.then_some(label.as_str()))
            .collect::<Vec<_>>()
            .join(", ");
        Some(
            A11yInfo::new(A11yRole::MultiSelectList, self.id().0)
                .value(value)
                .children(children),
        )
    }

    fn a11y_select_child(&mut self, index: usize) -> Option<M> {
        self.toggle(index)
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        if self.rect().is_empty() {
            return;
        }
        let pal = ctx.palette;
        for (i, label) in self.labels().iter().enumerate() {
            let rect = self.tag_rect(i);
            let radius = rect.height().min(rect.width()) * 0.5;
            let hovered = self.strip.hovered() == Some(i);
            let checked = self.checked[i];
            let (fill, ink) = if !state.enabled || !self.strip.option_enabled(i) {
                (pal.button_disabled, pal.text_disabled)
            } else if checked {
                (
                    if hovered {
                        pal.button_active_hover
                    } else {
                        pal.accent
                    },
                    pal.accent_text,
                )
            } else {
                (if hovered { pal.button_hover } else { pal.panel }, pal.text)
            };
            ctx.canvas.fill_round_rect(rect, radius, fill);
            if state.focused && state.focus_visible && self.focus_item() == Some(i) {
                ctx.canvas.stroke_round_rect(rect, radius, 2.0, pal.text);
            }
            let mut text = rect.inset(6.0_f32.min(rect.width() * 0.15), 0.0);
            if checked && text.width() >= 34.0 {
                let mark = Rect::new(text.left, text.top, text.left + 16.0, text.bottom);
                ctx.text(mark, "✓", TextStyleRole::Small, TextAlign::Center, ink);
                text.left += 16.0;
            }
            ctx.text_overflow(
                text,
                label,
                TextStyleRole::Small,
                TextAlign::Center,
                ink,
                TextOverflow::Ellipsis,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> WidgetInput {
        WidgetInput::Key(crate::event::KeyEvent {
            code,
            vk: 0,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
        })
    }

    #[test]
    fn steps_skip_disabled_and_clamp_after_replacement() {
        let mut steps = Steps::new("steps", &["A", "B", "C"], 0, |i| i);
        steps.set_step_disabled(1, true);
        assert_eq!(steps.input(key(KeyCode::Right)), Some(2));
        assert_eq!(
            steps.input(WidgetInput::ClickAt(steps.rect().center())),
            None
        );
        assert_eq!(steps.a11y_select_child(0), Some(0));
        assert!(steps.set_current(2));
        steps.set_labels(vec!["new".into()]);
        assert_eq!(steps.current(), Some(0));
        steps.set_labels(vec![]);
        assert_eq!(steps.current(), None);
        assert_eq!(steps.input(key(KeyCode::Right)), None);
    }

    #[test]
    fn tags_move_the_cursor_independently_and_leave_gaps_inert() {
        let mut tags = TagGroup::new("tags", &["A", "B", "C"], |items| items).checked(&[0, 0, 9]);
        tags.set_tag_disabled(1, true);
        assert_eq!(tags.input(key(KeyCode::Right)), None);
        assert_eq!(tags.focus_item(), Some(2));
        assert_eq!(tags.selected(), vec![0]);
        assert_eq!(tags.input(WidgetInput::Activate), Some(vec![0, 2]));
        let children = tags.a11y().unwrap().children;
        assert!(children[0].selected && children[2].selected && !children[1].enabled);
        assert_eq!(tags.a11y_select_child(1), None);
        assert_eq!(tags.a11y_select_child(0), Some(vec![2]));
        assert_eq!(
            tags.input(WidgetInput::ClickAt(Point::new(100.0, 8.0))),
            None
        );
        assert_eq!(
            tags.input(WidgetInput::ClickAt(children[0].rect.center())),
            Some(vec![0, 2])
        );
        tags.set_enabled(false);
        assert_eq!(tags.a11y_select_child(2), None);
        tags.set_labels(Vec::new());
        assert!(tags.selected().is_empty());
    }
}
