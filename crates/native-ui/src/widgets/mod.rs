// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Built-in widgets.

pub mod choices;
pub mod chrome;
pub mod color_picker;
pub mod combo;
pub mod content;
pub mod controls;
pub mod cover_wall;
pub mod custom;
pub mod data;
pub mod date_picker;
pub mod display;
pub mod edit;
pub mod editor;
pub mod feedback;
pub mod inputs;
pub(crate) mod inline;
pub mod level_meter;
pub mod list;
pub mod multi_select;
pub mod nav;
pub mod observers;
pub mod player;
pub mod playlist;
pub mod popover;
pub mod property;
pub mod scrollbar;
pub mod table;
pub mod text_content;
pub mod time_picker;
pub mod tree;

pub use choices::{Steps, TagGroup};
pub use chrome::{
    MenuBar, MenuButton, Ribbon, RibbonGroup, RibbonItem, RibbonItemSize, RibbonTab, SplitButton,
    StatusBar, StatusSegment, Toolbar, ToolbarItem,
};
pub use color_picker::ColorPicker;
pub use combo::ComboBox;
pub use content::{Avatar, Badge, BadgeTone, Divider, Icon, Kbd, Label, LabelStyle};
pub use controls::{
    Button, ButtonVariant, ColorSwatch, LabelSide, Pager, ProgressBar, Segmented, Slider, Tabs,
    Toggle,
};
pub use cover_wall::{Cover, CoverWall};
pub use custom::CustomWidget;
pub use data::{Gauge, RatingStars, Sparkline};
pub use date_picker::{Date, DatePicker};
pub use display::{Card, EmptyState, GroupBox, SectionTitle, StatCard, Toast, toast_size};
pub use edit::{NumberInput, TextEdit};
pub use editor::EditColors;
pub use feedback::{
    Banner, BannerKind, ProgressRing, Scrim, Snackbar, Spinner, TooltipCard,
};
pub use inputs::{
    Checkbox, NumberStepper, PasswordBox, RadioButton, RadioGroup, SearchBox, Switch, TextArea,
};
pub use level_meter::LevelMeter;
pub use list::ListView;
pub use multi_select::MultiSelectList;
pub use nav::{Accordion, Breadcrumb, Collapsible, NavItem, NavRail, Splitter};
pub use player::{PlaybackTransport, RepeatMode, TransportAction, WaveformSeekBar};
pub use playlist::PlaylistView;
pub use popover::{Popover, PopoverPlacement, place_popover};
pub use property::{PropertyGrid, PropertyKind, PropertyRow, PropertySection};
pub use scrollbar::{ScrollBarColors, ScrollBarStyle};
pub use table::{Table, TableColumn, TableRow};
pub use time_picker::{Time, TimePicker};
pub use tree::{TreeItem, TreeView};
pub use text_content::{CopyableText, MarqueeText, RichRun, RichText, RunStyle};

/// Move by selectable rows, stopping at the last available row on a short page.
/// The caller reveals the destination and sends at most one selection message.
fn navigation_row(
    key: crate::event::KeyCode,
    current: usize,
    count: usize,
    page: usize,
    selectable: impl Fn(usize) -> bool,
) -> Option<usize> {
    use crate::event::KeyCode;
    let enabled = |index: &usize| selectable(*index);
    match key {
        KeyCode::Home => (0..count).find(enabled),
        KeyCode::End => (0..count).rfind(enabled),
        KeyCode::Up | KeyCode::PageUp => {
            let steps = if key == KeyCode::Up { 1 } else { page };
            (0..current.min(count))
                .rev()
                .filter(enabled)
                .take(steps)
                .last()
        }
        KeyCode::Down | KeyCode::PageDown => {
            let steps = if key == KeyCode::Down { 1 } else { page };
            (current.saturating_add(1)..count)
                .filter(enabled)
                .take(steps)
                .last()
        }
        _ => None,
    }
}
