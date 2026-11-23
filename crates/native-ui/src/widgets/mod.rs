// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Built-in widgets.

pub mod controls;
pub mod display;
pub mod list;

pub use controls::{Button, ColorSwatch, Pager, ProgressBar, Segmented, Slider, Tabs, Toggle};
pub use display::{Card, EmptyState, SectionTitle, StatCard, Toast, toast_size};
pub use list::ListView;
