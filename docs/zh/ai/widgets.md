# Bamboo Native UI — 控件速查表

面向 AI 助手的紧凑索引。`M` 是应用的消息类型。所有类型都从 `bamboo_native_ui::widgets` 导入。**M7.9：** 下表每个控件都有标准 `type="…"` 名，装上 `Ui::with_standard_registry()`（或 `set_widget_registry(WidgetRegistry::standard())`）后，`.buixml` 文档即可创建任意一个。交互型需要 `command="…"` 加命令表；数据型由子列表（`<item>`、`<row>`、`<node>` 等）种子化。

## 文本与内容

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Label`](../widgets/content/label.md) | `Label::new(id, text)` | — | `type="label"`；`color`、`text-style` |
| [`Icon`](../widgets/content/icon.md) | `Icon::new(id, glyph: char)` | — | `type="icon"`；`glyph`、`tint` |
| [`Badge`](../widgets/content/badge.md) | `Badge::new(id, text)` | `.removable(Fn() -> M)` | `type="badge"`；`tone` |
| [`Divider`](../widgets/content/divider.md) | `Divider::new(id)` | — | `type="divider"` |
| [`Avatar`](../widgets/content/avatar.md) | `Avatar::new(id, name)` | — | `type="avatar"`；`initials`、`tint`、`ring`、`image` |
| [`Kbd`](../widgets/content/kbd.md) | `Kbd::new(id, text)` | — | `type="kbd"`；`shortcut` |
| [`CopyableText`](../widgets/content/copyable-text.md) | `CopyableText::new(id, text)` | `.copyable(Fn() -> M)` | type="copyable-text"|
| [`MarqueeText`](../widgets/content/marquee-text.md) | `MarqueeText::new(id, text)` | —（应用调用 `advance(dt)`） | type="marquee-text"|
| [`RichText`](../widgets/content/rich-text.md) | `RichText::new(id).run(..)` | `.on_link(Fn(id) -> M)` | type="rich-text" ；`<run>`|

## 输入

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Checkbox`](../widgets/inputs/checkbox.md) | `Checkbox::new(id, label, checked, Fn(bool) -> M)` | `Fn(bool) -> M` | type="checkbox"|
| [`RadioButton`](../widgets/inputs/radio-button.md) | `RadioButton::new(id, label, selected, Fn() -> M)` | `Fn() -> M` | type="radio-button"|
| [`RadioGroup`](../widgets/inputs/radio-group.md) | `RadioGroup::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="radio-group"|
| [`SearchBox`](../widgets/inputs/search-box.md) | `SearchBox::new(id, text, Fn(String) -> M)` | `Fn(String) -> M` | type="search-box"|
| [`TextEdit`](../widgets/inputs/text-edit.md) | `TextEdit::new(id, text, Fn(String) -> M)` | `Fn(String) -> M` + 自有的 `on_*` | type="text-edit" ；别名 `PasswordBox`、`TextArea`|
| [`NumberInput`](../widgets/inputs/number-input.md) | `NumberInput::new(id, i64, RangeInclusive<i64>, Fn(i64) -> M)` | `Fn(i64) -> M` | type="number-input" ；别名 `NumberStepper`|
| [`ComboBox`](../widgets/inputs/combo-box.md) | `ComboBox::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="combo-box" ；`<option>`|
| [`MultiSelectList`](../widgets/inputs/multi-select-list.md) | `MultiSelectList::new(id, &[&str], Fn(Vec<usize>) -> M)` | `Fn(Vec<usize>) -> M` | type="multi-select-list"|

## 控件

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Button`](../widgets/controls/button.md) | `Button::new(id, label, M)` | `M` | `type="button"`，`command` 必需 |
| [`Toggle`](../widgets/controls/toggle.md) | `Toggle::new(id, label, on, Fn(bool) -> M)` | `Fn(bool) -> M` | `type="toggle"`，`command` 必需；别名 `Switch` |
| [`Segmented`](../widgets/controls/segmented.md) | `Segmented::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="segmented" ；`<option>`|
| [`Steps`](../widgets/controls/steps.md) | `Steps::new(id, &[&str], current, on_select)` | `Fn(usize) -> M` | `type="steps"`, `<option>` |
| [`TagGroup`](../widgets/controls/tag-group.md) | `TagGroup::new(id, &[&str], on_change)` | `Fn(Vec<usize>) -> M` | `type="tag-group"`, `<option>` |
| [`Tabs`](../widgets/controls/tabs.md) | `Tabs::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M`；`.closable(Fn(usize) -> M)` | type="tabs" ；`<option>`|
| [`Slider`](../widgets/controls/slider.md) | `Slider::new(id, f32, RangeInclusive<f32>, Fn(f32) -> M)` | `Fn(f32) -> M`；拖拽回调 | `type="slider"`，`command` 必需 |
| [`ProgressBar`](../widgets/controls/progress-bar.md) | `ProgressBar::new(id, value: f32)` | — | `type="progress"` |
| [`Pager`](../widgets/controls/pager.md) | `Pager::new(id, page, pages, Fn(i32) -> M)` | `Fn(i32) -> M`（`-1`/`+1`） | type="pager" ；`<page>`|
| [`ColorSwatch`](../widgets/controls/color-swatch.md) | `ColorSwatch::new(id, Color, label)` | — | type="color-swatch"|

## 选择器

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`ColorPicker`](../widgets/pickers/color-picker.md) | `ColorPicker::new(id, Color, Fn(Color) -> M)` / `new_rgba` | `Fn(Color) -> M`、`Fn(Rgba) -> M` | type="color-picker"|
| [`DatePicker`](../widgets/pickers/date-picker.md) | `DatePicker::new(id, Date, Fn(Date) -> M)` | `Fn(Date) -> M` | type="date-picker"|
| [`TimePicker`](../widgets/pickers/time-picker.md) | `TimePicker::new(id, Time, Fn(Time) -> M)` | `Fn(Time) -> M` | type="time-picker"|

## 数据与集合

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Sparkline`](../widgets/data/sparkline.md) | `Sparkline::new(id, &[f32])` | — | type="sparkline" ；`<point value>`|
| [`LevelMeter`](../widgets/data/level-meter.md) | `LevelMeter::new(id, value: f32)` | — | `type="level-meter"` |
| [`Gauge`](../widgets/data/gauge.md) | `Gauge::new(id, value: f32)` | — | type="gauge"|
| [`RatingStars`](../widgets/data/rating-stars.md) | `RatingStars::new(id, stars, value, Fn(u8) -> M)` | `Fn(u8) -> M` | type="rating-stars"|
| [`ListView`](../widgets/data/list-view.md) | `ListView::new(id).rows(Vec<Row>)` | `.on_activate(Fn(usize) -> M)` | type="list-view" ；`<item>`|
| [`Table`](../widgets/data/table.md) | `Table::new(id).columns(..).rows(..)` | `on_select/activate/header_click/column_resize/column_reorder/cell_edit` | type="table" ；`<column>/<row>/<cell>`|
| [`TreeView`](../widgets/data/tree-view.md) | `TreeView::new(id).items(Vec<TreeItem>)` | `on_select/activate/toggle/rename/move/drag_*` | type="tree-view" ；`<node>`|
| [`PropertyGrid`](../widgets/data/property-grid.md) | `PropertyGrid::new(id).sections(Vec<PropertySection>)` | `on_select/activate/change` | type="property-grid" ；`<section>`|

## 导航

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Accordion`](../widgets/navigation/accordion.md) | `Accordion::new(id, &[&str], Fn(usize, bool) -> M)` | `Fn(usize, bool) -> M` | type="accordion" ；别名 `Collapsible`|
| [`Breadcrumb`](../widgets/navigation/breadcrumb.md) | `Breadcrumb::new(id, &[&str], Fn(usize) -> M)` | `Fn(usize) -> M` | type="breadcrumb" ；`<step>`|
| [`NavRail`](../widgets/navigation/nav-rail.md) | `NavRail::new(id, &[&str], selected, Fn(usize) -> M)` | `Fn(usize) -> M` | type="nav-rail" ；`<step>`|
| [`Splitter`](../widgets/navigation/splitter.md) | `Splitter::vertical/horizontal(id, Fn(f32) -> M)` | `Fn(f32) -> M` | type="splitter"|

## 反馈

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Spinner`](../widgets/feedback/spinner.md) | `Spinner::new(id)` | —（`advance(dt)`） | `type="spinner"` |
| [`ProgressRing`](../widgets/feedback/progress-ring.md) | `ProgressRing::new(id, value: f32)` | — | type="progress-ring"|
| [`Banner`](../widgets/feedback/banner.md) | `Banner::new(id, BannerKind, title)` | `.action(..)`、`.closable(..)` | type="banner" ；`body`|
| [`TooltipCard`](../widgets/feedback/tooltip-card.md) | `TooltipCard::new(id, title)` | — | type="tooltip-card"|
| [`Scrim`](../widgets/feedback/scrim.md) | `Scrim::new(id)` | — | type="scrim"|
| [`Toast`](../widgets/feedback/toast.md) | `Toast::new(id)` + `.show(text, error)` | —（应用定时器） | type="toast" ；`message`、`error`；别名 `Snackbar`|

## 显示

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Card`](../widgets/display/card.md) | `Card::new(id, title, body)` | — | `type="card"`；`title`、`body`、`emphasis` |
| [`GroupBox`](../widgets/display/group-box.md) | `GroupBox::new(id, title)` | — | type="group-box"|
| [`StatCard`](../widgets/display/stat-card.md) | `StatCard::new(id, value, label)` | — | type="stat-card"|
| [`EmptyState`](../widgets/display/empty-state.md) | `EmptyState::new(id, title, hint)` | — | type="empty-state"|
| [`SectionTitle`](../widgets/display/section-title.md) | `SectionTitle::new(id, label)` | — | type="section-title" ；`color`|

## 播放器与媒体

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`WaveformSeekBar`](../widgets/player/waveform-seek-bar.md) | `WaveformSeekBar::new(id, progress, Fn(f32) -> M)` | 跳转 + 拖拽回调 | type="waveform-seek-bar"|
| [`PlaybackTransport`](../widgets/player/playback-transport.md) | `PlaybackTransport::new(id, Fn(TransportAction) -> M)` | `TransportAction` | type="playback-transport"|
| [`CoverWall`](../widgets/player/cover-wall.md) | `CoverWall::new(id).covers(Vec<Cover>)` | `on_open`、`on_select` | type="cover-wall" ；`<cover>`|
| [`PlaylistView`](../widgets/player/playlist-view.md) | `PlaylistView::new(id).rows(Vec<Row>)` | `on_select/activate/reorder` | type="playlist-view" ；`<track>`|

## 窗口装饰

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`MenuBar`](../widgets/chrome/menu-bar.md) | `MenuBar::new(id, Fn(u32) -> M)` | `Fn(u32) -> M` | type="menu-bar"|
| [`MenuButton`](../widgets/chrome/menu-button.md) | `MenuButton::new(id, label, Menu, Fn(u32) -> M)` | `Fn(u32) -> M` | type="menu-button"|
| [`SplitButton`](../widgets/chrome/split-button.md) | `SplitButton::new(id, label, Menu, Fn() -> M, Fn(u32) -> M)` | 主操作 + command | type="split-button"|
| [`Toolbar`](../widgets/chrome/toolbar.md) | `Toolbar::new(id, Vec<ToolbarItem>, Fn(u32) -> M)` | `Fn(u32) -> M` | type="toolbar"|
| [`StatusBar`](../widgets/chrome/status-bar.md) | `StatusBar::new(id).segment(..)` | — | type="status-bar" ；`<segment>`|
| [`Ribbon`](../widgets/chrome/ribbon.md) | `Ribbon::new(id, Vec<RibbonTab>, Fn(u32) -> M)` | command + `on_tab` | type="ribbon"|

## 覆盖层与自定义

| 控件 | 构造器 | 消息 | XML |
|---|---|---|---|
| [`Popover`](../widgets/overlay/popover.md) | `Popover::new(id).anchor(rect)` | `.on_dismiss(Fn() -> M)` | type="popover"|
| [`CustomWidget`](../widgets/custom/custom-widget.md) | `CustomWidget::new(id, paint_closure)` | `.input(FnMut(Rect, WidgetInput) -> Option<M>)` | type="custom-widget" ；通过皮肤协议支持的 `x-*`|

## 共享观察者构造器

可用于 Button、Toggle、Segmented、Tabs、Slider、Checkbox、RadioButton、
RadioGroup、ComboBox、MultiSelectList、ListView、ColorPicker、DatePicker、
TimePicker、MenuBar、MenuButton、SplitButton、Toolbar：

`.on_click(Fn(Point) -> Option<M>)`、`.on_right_click(..)`、
`.on_double_click(..)`、`.on_key_down(Fn(KeyEvent) -> Option<M>)`、
`.on_key_up(..)`、`.on_focus_gained(Fn(FocusEvent) -> Option<M>)`、
`.on_focus_lost(..)`。

`TextEdit` 定义了自己的 `on_change`、`on_char`、`on_click`、`on_key_down`、
`on_key_up`。任意控件 id 也可以用 `Ui::bind(id, Trigger, ..)` 绑定；
触发器为 `Click, DoubleClick, RightClick, HoverEnter, HoverLeave, Wheel,
Activate, DragStart, DragEnd, ValueChange`。
