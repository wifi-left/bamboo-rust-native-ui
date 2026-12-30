// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Segmented level display with an optional peak marker.

use crate::a11y::{A11yInfo, A11yRole};
use crate::geometry::Rect;
use crate::props::ContentCaps;
use crate::skin::{SkinAttrDecl, SkinValue, SkinValueKind};
use crate::widget::{Widget, WidgetId, WidgetInput, WidgetPaint, WidgetState};

const ATTRS: &[SkinAttrDecl] = &[
    SkinAttrDecl::new("segments", SkinValueKind::Number),
    SkinAttrDecl::new("peak", SkinValueKind::Number),
];

/// A horizontal signal meter. Values and peak positions are fractions in
/// 0..=1. The application controls peak hold and decay via set_peak.
pub struct LevelMeter {
    id: WidgetId,
    rect: Rect,
    value: f32,
    peak: Option<f32>,
    segments: usize,
}

fn fraction(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

impl LevelMeter {
    pub fn new(id: &'static str, value: f32) -> Self {
        Self {
            id: WidgetId::new(id),
            rect: Rect::from_xywh(0.0, 0.0, 200.0, 20.0),
            value: fraction(value),
            peak: None,
            segments: 20,
        }
    }

    pub fn segments(mut self, count: usize) -> Self {
        self.set_segments(count);
        self
    }

    pub fn peak(mut self, peak: f32) -> Self {
        self.set_peak(Some(peak));
        self
    }

    pub fn value_now(&self) -> f32 {
        self.value
    }
    pub fn peak_value(&self) -> Option<f32> {
        self.peak
    }
    pub fn segment_count(&self) -> usize {
        self.segments
    }

    pub fn set_value(&mut self, value: f32) -> bool {
        let value = fraction(value);
        if value == self.value {
            return false;
        }
        self.value = value;
        true
    }

    pub fn set_peak(&mut self, peak: Option<f32>) -> bool {
        let peak = peak.map(fraction);
        if self.peak == peak {
            return false;
        }
        self.peak = peak;
        true
    }

    pub fn set_segments(&mut self, count: usize) -> bool {
        let count = count.clamp(1, 128);
        if count == self.segments {
            return false;
        }
        self.segments = count;
        true
    }
}

impl<M> Widget<M> for LevelMeter {
    fn id(&self) -> WidgetId {
        self.id
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn rect(&self) -> Rect {
        self.rect
    }
    fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
    }
    fn preferred_height(&self, _: f32) -> f32 {
        20.0
    }
    fn focusable(&self) -> bool {
        false
    }
    fn content_caps(&self) -> ContentCaps {
        ContentCaps::VALUE
    }
    fn set_value(&mut self, value: f32) {
        LevelMeter::set_value(self, value);
    }
    fn skin_attrs(&self) -> &'static [SkinAttrDecl] {
        ATTRS
    }
    fn validate_skin_attr(&self, name: &str, value: &SkinValue<'_>) -> bool {
        match (name, value) {
            ("segments", SkinValue::Number(v)) => v.fract() == 0.0 && (1.0..=128.0).contains(v),
            ("peak", SkinValue::Number(v)) => (0.0..=1.0).contains(v),
            _ => false,
        }
    }
    fn apply_skin_attr(&mut self, name: &str, value: &SkinValue<'_>) {
        match (name, value) {
            ("segments", SkinValue::Number(v)) => {
                self.set_segments(*v as usize);
            }
            ("peak", SkinValue::Number(v)) => {
                self.set_peak(Some(*v as f32));
            }
            _ => {}
        }
    }
    fn input(&mut self, _: WidgetInput) -> Option<M> {
        None
    }

    fn a11y(&self) -> Option<A11yInfo> {
        Some(
            A11yInfo::new(A11yRole::ProgressBar, self.id.0)
                .range(0.0, 1.0, self.value as f64)
                .value(format!("{:.0}%", self.value * 100.0))
                .display_only(),
        )
    }

    fn paint(&self, ctx: &mut WidgetPaint<'_>, state: &WidgetState) {
        if self.rect.is_empty() {
            return;
        }
        let pal = ctx.palette;
        let width = self.rect.width();
        // Keep each segment legible in a very narrow viewport.
        let count = self.segments.min((width / 3.0).floor().max(1.0) as usize);
        let gap = 2.0_f32.min(width / count as f32 * 0.25);
        let pitch = (width + gap) / count as f32;
        let level = self.value * count as f32;
        let active = if state.enabled {
            pal.accent
        } else {
            pal.text_disabled
        };
        for i in 0..count {
            let rect = Rect::from_xywh(
                self.rect.left + pitch * i as f32,
                self.rect.top,
                pitch - gap,
                self.rect.height(),
            );
            let fill = (level - i as f32).clamp(0.0, 1.0);
            if fill < 1.0 {
                ctx.canvas.fill_rect(rect, pal.divider);
            }
            if fill > 0.0 {
                ctx.canvas.fill_rect(
                    Rect::new(
                        rect.left,
                        rect.top,
                        rect.left + rect.width() * fill,
                        rect.bottom,
                    ),
                    active,
                );
            }
        }
        if let Some(peak) = self.peak {
            let x = self.rect.left + (width - 2.0).max(0.0) * peak;
            ctx.canvas.fill_rect(
                Rect::from_xywh(x, self.rect.top, width.min(2.0), self.rect.height()),
                pal.text,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_signal_and_exposes_normalized_value() {
        let mut meter = LevelMeter::new("signal", f32::NAN).segments(0).peak(2.0);
        assert_eq!(meter.value_now(), 0.0);
        assert_eq!(meter.peak_value(), Some(1.0));
        assert_eq!(meter.segment_count(), 1);
        assert!(meter.set_peak(None));
        assert!(meter.set_value(0.75));
        let info = <LevelMeter as Widget<()>>::a11y(&meter).unwrap();
        assert_eq!(info.value.as_deref(), Some("75%"));
        assert!(!<LevelMeter as Widget<()>>::validate_skin_attr(
            &meter,
            "segments",
            &SkinValue::Number(2.5)
        ));
    }
}
