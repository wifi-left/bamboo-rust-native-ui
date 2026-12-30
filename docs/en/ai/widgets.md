# Bamboo Native UI — widget lookup table

Compact index for AI assistants. `M` is the application message type. All types
are imported from `bamboo_native_ui::widgets`. **M7.9:** every widget below has a
standard `type="…"` name, so a `.buixml` document can create any of them once
`Ui::with_standard_registry()` (or `set_widget_registry(WidgetRegistry::standard())`)
is installed. Interactive types need `command="…"` plus a command table; data
containers are seeded by their child list (`<item>`, `<row>`, `<node>`, …).

## Content

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Label`](../widgets/content/label.md) | `Label::new(id, text)` | — | `type="label"`; `color`, `text-style` |
| [`Icon`](../widgets/content/icon.md) | `Icon::new(id, glyph: char)` | — | `type="icon"`; `glyph`, `tint` |
| [`Badge`](../widgets/content/badge.md) | `Badge::new(id, text)` | `.removable(Fn() -> M)` | `type="badge"`; `tone` |
| [`Divider`](../widgets/content/divider.md) | `Divider::new(id)` | — | `type="divider"` |
| [`Avatar`](../widgets/content/avatar.md) | `Avatar::new(id, name)` | — | `type="avatar"`; `initials`, `tint`, `ring`, `image` |
| [`Kbd`](../widgets/content/kbd.md) | `Kbd::new(id, text)` | — | `type="kbd"`; `shortcut` |
| [`CopyableText`](../widgets/content/copyable-text.md) | `CopyableText::new(id, text)` | `.copyable(Fn() -> M)` | type="copyable-text"|
| [`MarqueeText`](../widgets/content/marquee-text.md) | `MarqueeText::new(id, text)` | — (app calls `advance(dt)`) | type="marquee-text"|
| [`RichText`](../widgets/content/rich-text.md) | `RichText::new(id).run(..)` | `.on_link(Fn(id) -> M)` | type="rich-text" ; `<run>`|

## Input

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Checkbox`](../widgets/inputs/checkbox.md) | `Checkbox::new(id, label, checked, Fn(bool) -> M)` | `Fn(bool) -> M` | type="checkbox"|
| [`RadioButton`](../widgets/inputs/radio-button.md) | `RadioButton::new(id, label, selected, Fn() -> M)` | `Fn() -> M` | type="radio-button"|
| [`RadioGroup`](../widgets/inputs/radio-group.md) | `RadioGroup::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="radio-group"|
| [`SearchBox`](../widgets/inputs/search-box.md) | `SearchBox::new(id, text, Fn(String) -> M)` | `Fn(String) -> M` | type="search-box"|
| [`TextEdit`](../widgets/inputs/text-edit.md) | `TextEdit::new(id, text, Fn(String) -> M)` | `Fn(String) -> M` + own `on_*` | type="text-edit" ; aliases `PasswordBox`, `TextArea`|
| [`NumberInput`](../widgets/inputs/number-input.md) | `NumberInput::new(id, i64, RangeInclusive<i64>, Fn(i64) -> M)` | `Fn(i64) -> M` | type="number-input" ; alias `NumberStepper`|
| [`ComboBox`](../widgets/inputs/combo-box.md) | `ComboBox::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="combo-box" ; `<option>`|
| [`MultiSelectList`](../widgets/inputs/multi-select-list.md) | `MultiSelectList::new(id, &[&str], Fn(Vec<usize>) -> M)` | `Fn(Vec<usize>) -> M` | type="multi-select-list"|

## Controls

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Button`](../widgets/controls/button.md) | `Button::new(id, label, M)` | `M` | `type="button"`, `command` required |
| [`Toggle`](../widgets/controls/toggle.md) | `Toggle::new(id, label, on, Fn(bool) -> M)` | `Fn(bool) -> M` | `type="toggle"`, `command` required; alias `Switch` |
| [`Segmented`](../widgets/controls/segmented.md) | `Segmented::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="segmented" ; `<option>`|
| [`Steps`](../widgets/controls/steps.md) | `Steps::new(id, &[&str], current, on_select)` | `Fn(usize) -> M` | `type="steps"`, `<option>` |
| [`TagGroup`](../widgets/controls/tag-group.md) | `TagGroup::new(id, &[&str], on_change)` | `Fn(Vec<usize>) -> M` | `type="tag-group"`, `<option>` |
| [`Tabs`](../widgets/controls/tabs.md) | `Tabs::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M`; `.closable(Fn(usize) -> M)` | type="tabs" ; `<option>`|
| [`Slider`](../widgets/controls/slider.md) | `Slider::new(id, f32, RangeInclusive<f32>, Fn(f32) -> M)` | `Fn(f32) -> M`; drag callbacks | `type="slider"`, `command` required |
| [`ProgressBar`](../widgets/controls/progress-bar.md) | `ProgressBar::new(id, value: f32)` | — | `type="progress"` |
| [`Pager`](../widgets/controls/pager.md) | `Pager::new(id, page, pages, Fn(i32) -> M)` | `Fn(i32) -> M` (`-1`/`+1`) | type="pager" ; `<page>`|
| [`ColorSwatch`](../widgets/controls/color-swatch.md) | `ColorSwatch::new(id, Color, label)` | — | type="color-swatch"|

## Pickers

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`ColorPicker`](../widgets/pickers/color-picker.md) | `ColorPicker::new(id, Color, Fn(Color) -> M)` / `new_rgba` | `Fn(Color) -> M`, `Fn(Rgba) -> M` | type="color-picker"|
| [`DatePicker`](../widgets/pickers/date-picker.md) | `DatePicker::new(id, Date, Fn(Date) -> M)` | `Fn(Date) -> M` | type="date-picker"|
| [`TimePicker`](../widgets/pickers/time-picker.md) | `TimePicker::new(id, Time, Fn(Time) -> M)` | `Fn(Time) -> M` | type="time-picker"|

## Data

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Sparkline`](../widgets/data/sparkline.md) | `Sparkline::new(id, &[f32])` | — | type="sparkline" ; `<point value>`|
| [`LevelMeter`](../widgets/data/level-meter.md) | `LevelMeter::new(id, value: f32)` | — | `type="level-meter"` |
| [`Gauge`](../widgets/data/gauge.md) | `Gauge::new(id, value: f32)` | — | type="gauge"|
| [`RatingStars`](../widgets/data/rating-stars.md) | `RatingStars::new(id, stars, value, Fn(u8) -> M)` | `Fn(u8) -> M` | type="rating-stars"|
| [`ListView`](../widgets/data/list-view.md) | `ListView::new(id).rows(Vec<Row>)` | `.on_activate(Fn(usize) -> M)` | type="list-view" ; `<item>`|
| [`Table`](../widgets/data/table.md) | `Table::new(id).columns(..).rows(..)` | `on_select/activate/header_click/column_resize/column_reorder/cell_edit` | type="table" ; `<column>/<row>/<cell>`|
| [`TreeView`](../widgets/data/tree-view.md) | `TreeView::new(id).items(Vec<TreeItem>)` | `on_select/activate/toggle/rename/move/drag_*` | type="tree-view" ; `<node>`|
| [`PropertyGrid`](../widgets/data/property-grid.md) | `PropertyGrid::new(id).sections(Vec<PropertySection>)` | `on_select/activate/change` | type="property-grid" ; `<section>`|

## Navigation

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Accordion`](../widgets/navigation/accordion.md) | `Accordion::new(id, &[&str], Fn(usize, bool) -> M)` | `Fn(usize, bool) -> M` | type="accordion" ; alias `Collapsible`|
| [`Breadcrumb`](../widgets/navigation/breadcrumb.md) | `Breadcrumb::new(id, &[&str], Fn(usize) -> M)` | `Fn(usize) -> M` | type="breadcrumb" ; `<step>`|
| [`NavRail`](../widgets/navigation/nav-rail.md) | `NavRail::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="nav-rail" ; `<step>`|
| [`Splitter`](../widgets/navigation/splitter.md) | `Splitter::vertical/horizontal(id, Fn(f32) -> M)` | `Fn(f32) -> M` | type="splitter"|

## Feedback

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Spinner`](../widgets/feedback/spinner.md) | `Spinner::new(id)` | — (`advance(dt)`) | `type="spinner"` |
| [`ProgressRing`](../widgets/feedback/progress-ring.md) | `ProgressRing::new(id, value: f32)` | — | type="progress-ring"|
| [`Banner`](../widgets/feedback/banner.md) | `Banner::new(id, BannerKind, title)` | `.action(..)`, `.closable(..)` | type="banner" ; `body`|
| [`TooltipCard`](../widgets/feedback/tooltip-card.md) | `TooltipCard::new(id, title)` | — | type="tooltip-card"|
| [`Scrim`](../widgets/feedback/scrim.md) | `Scrim::new(id)` | — | type="scrim"|
| [`Toast`](../widgets/feedback/toast.md) | `Toast::new(id)` + `.show(text, error)` | — (app timer) | type="toast" ; `message`, `error`; alias `Snackbar`|

## Display

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Card`](../widgets/display/card.md) | `Card::new(id, title, body)` | — | `type="card"`; `title`, `body`, `emphasis` |
| [`GroupBox`](../widgets/display/group-box.md) | `GroupBox::new(id, title)` | — | type="group-box"|
| [`StatCard`](../widgets/display/stat-card.md) | `StatCard::new(id, value, label)` | — | type="stat-card"|
| [`EmptyState`](../widgets/display/empty-state.md) | `EmptyState::new(id, title, hint)` | — | type="empty-state"|
| [`SectionTitle`](../widgets/display/section-title.md) | `SectionTitle::new(id, label)` | — | type="section-title" ; `color`|

## Player

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`WaveformSeekBar`](../widgets/player/waveform-seek-bar.md) | `WaveformSeekBar::new(id, progress, Fn(f32) -> M)` | seek + drag callbacks | type="waveform-seek-bar"|
| [`PlaybackTransport`](../widgets/player/playback-transport.md) | `PlaybackTransport::new(id, Fn(TransportAction) -> M)` | `TransportAction` | type="playback-transport"|
| [`CoverWall`](../widgets/player/cover-wall.md) | `CoverWall::new(id).covers(Vec<Cover>)` | `on_open`, `on_select` | type="cover-wall" ; `<cover>`|
| [`PlaylistView`](../widgets/player/playlist-view.md) | `PlaylistView::new(id).rows(Vec<Row>)` | `on_select/activate/reorder` | type="playlist-view" ; `<track>`|

## Chrome

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`MenuBar`](../widgets/chrome/menu-bar.md) | `MenuBar::new(id, Fn(u32) -> M)` | `Fn(u32) -> M` | type="menu-bar"|
| [`MenuButton`](../widgets/chrome/menu-button.md) | `MenuButton::new(id, label, Menu, Fn(u32) -> M)` | `Fn(u32) -> M` | type="menu-button"|
| [`SplitButton`](../widgets/chrome/split-button.md) | `SplitButton::new(id, label, Menu, Fn() -> M, Fn(u32) -> M)` | primary + command | type="split-button"|
| [`Toolbar`](../widgets/chrome/toolbar.md) | `Toolbar::new(id, Vec<ToolbarItem>, Fn(u32) -> M)` | `Fn(u32) -> M` | type="toolbar"|
| [`StatusBar`](../widgets/chrome/status-bar.md) | `StatusBar::new(id).segment(..)` | — | type="status-bar" ; `<segment>`|
| [`Ribbon`](../widgets/chrome/ribbon.md) | `Ribbon::new(id, Vec<RibbonTab>, Fn(u32) -> M)` | command + `on_tab` | type="ribbon"|

## Overlay and custom

| Widget | Constructor | Messages | XML |
|---|---|---|---|
| [`Popover`](../widgets/overlay/popover.md) | `Popover::new(id).anchor(rect)` | `.on_dismiss(Fn() -> M)` | type="popover"|
| [`CustomWidget`](../widgets/custom/custom-widget.md) | `CustomWidget::new(id, paint_closure)` | `.input(FnMut(Rect, WidgetInput) -> Option<M>)` | type="custom-widget" ; `x-*` via skin protocol|

## Shared observer builders

Available on Button, Toggle, Segmented, Tabs, Slider, Checkbox, RadioButton,
RadioGroup, ComboBox, MultiSelectList, ListView, ColorPicker, DatePicker,
TimePicker, MenuBar, MenuButton, SplitButton, Toolbar:

`.on_click(Fn(Point) -> Option<M>)`, `.on_right_click(..)`,
`.on_double_click(..)`, `.on_key_down(Fn(KeyEvent) -> Option<M>)`,
`.on_key_up(..)`, `.on_focus_gained(Fn(FocusEvent) -> Option<M>)`,
`.on_focus_lost(..)`.

`TextEdit` defines its own `on_change`, `on_char`, `on_click`, `on_key_down`,
`on_key_up`. Any widget id can also be bound with `Ui::bind(id, Trigger, ..)`;
triggers are `Click, DoubleClick, RightClick, HoverEnter, HoverLeave, Wheel,
Activate, DragStart, DragEnd, ValueChange`.
