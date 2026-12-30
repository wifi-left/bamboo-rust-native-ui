// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Document-created widgets (M7.7, D148).
//!
//! Until M7.7 a layout document could only *address* widgets the application
//! already built. A [`WidgetRegistry<M>`] changes that: an entry with
//! `type="button"` creates the widget when its id does not exist yet, using the
//! factory registered for that type name. The library ships a small standard
//! set ([`WidgetRegistry::standard`]); a third-party crate registers its own
//! names from its own code — no library change, no `TypeId` table.
//!
//! A created widget is an ordinary widget: the entry's geometry, shared
//! content, surface/font and local skin data apply through the same applier as
//! for an addressed one, and the factory only supplies the constructor. That is
//! why a factory may build with empty text: the file's `label`/`text`/
//! `selected` values arrive after creation.
//!
//! What a factory cannot invent is the application's message value:
//!
//! ```ignore
//! let mut registry = WidgetRegistry::<Msg>::standard();
//! registry.set_commands(|id| match id {
//!     101 => Some(Msg::Save),
//!     _ => None,
//! });
//! ui.set_widget_registry(registry);
//! ```
//!
//! `<widget id="save" type="button" command="101" …/>` then creates a `Button`
//! whose click reports `Msg::Save`. `M` need not be `Clone` for the standard
//! set except for the value-reporting controls (`toggle`, `slider`), whose
//! callback produces the same message on every change; the state itself is read
//! back through the typed accessors.
//!
//! Created widgets are owned by the document: a reload that no longer declares
//! an id removes it, and [`crate::Ui::clear_layout`] removes every created
//! widget. They are inserted in the **page layer** — before the first backdrop
//! widget (a `Scrim`), or at the end when there is none — so a modal overlay
//! keeps painting above them.

use crate::geometry::{Rect, Size};
/// The shared content vocabulary a spec exposes (`text`/`label`/`value`/…).
pub use bamboo_native_ui_layout_core::model::ContentAttr;
use crate::skin::SkinElement;
use crate::theme::Palette;
use crate::widget::{Widget, WidgetId};

/// Everything a factory may read about the entry that is creating a widget.
///
/// Geometry is the rectangle resolved for the current breakpoint; content and
/// local data are the file's values (the applier writes them right after the
/// widget is inserted, so a factory usually only needs the command).
pub struct WidgetSpec<'a> {
    pub id: WidgetId,
    pub rect: Rect,
    /// Shared content initial values, in source order.
    pub content: &'a [ContentAttr],
    /// Widget-local attributes (raw strings, source order).
    pub attrs: &'a [(String, String)],
    /// Widget-local child elements.
    pub children: &'a [SkinElement],
    /// The entry's `command` value, when the file declares one.
    pub command: Option<u32>,
    /// 1-based source line and path, for factory diagnostics.
    pub line: usize,
    pub path: &'a str,
}

impl WidgetSpec<'_> {
    pub fn id(&self) -> WidgetId {
        self.id
    }

    /// The first `label`/`text` content value, the usual constructor text.
    pub fn label(&self) -> Option<&str> {
        self.content.iter().find_map(|item| match item {
            ContentAttr::Label(text) | ContentAttr::Text(text) => Some(text.as_str()),
            _ => None,
        })
    }

    /// One local attribute value.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Why a factory could not build the widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FactoryError {
    /// The factory needs something the document did not supply (`"command"`),
    /// reported as `xml.command.missing`.
    Missing(&'static str),
    /// The factory refused the entry; the text is developer-facing and becomes
    /// `xml.type.create`.
    Rejected(String),
}

impl FactoryError {
    /// A refusal with an explanation.
    pub fn rejected(message: impl Into<String>) -> Self {
        Self::Rejected(message.into())
    }
}

/// Resolves a document `command` attribute to the application's message.
///
/// One id maps to one value: a value-reporting control (`toggle`, `slider`)
/// reports its command on every change and the application reads the new state
/// back through the typed accessors, which keeps `M` free of a `Clone` bound
/// for click-only controls. A blanket implementation covers plain closures.
pub trait CommandMap<M> {
    fn message(&self, command: u32) -> Option<M>;
}

impl<M, F> CommandMap<M> for F
where
    F: Fn(u32) -> Option<M>,
{
    fn message(&self, command: u32) -> Option<M> {
        self(command)
    }
}

/// A command table kept as plain data: command id → message value.
///
/// Same role as the `set_commands` closure, but the mapping is data an
/// application can load from a file, build in a loop, or pass around, instead
/// of a `match` written in Rust. `M: Clone` on the `CommandMap` impl because a
/// created control may report the same message on every interaction.
///
/// ```
/// use bamboo_native_ui::creation::{CommandTable, WidgetRegistry};
///
/// #[derive(Clone)]
/// enum Msg { Save, Quit }
///
/// let mut table = CommandTable::new();
/// table.insert(101, Msg::Save);
/// table.insert(102, Msg::Quit);
///
/// let mut registry = WidgetRegistry::<Msg>::standard();
/// registry.set_commands(table);
/// ```
#[derive(Clone, Debug)]
pub struct CommandTable<M> {
    entries: Vec<(u32, M)>,
}

impl<M> Default for CommandTable<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M> CommandTable<M> {
    /// An empty table.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Insert or replace one `command → message` mapping.
    pub fn insert(&mut self, command: u32, message: M) -> &mut Self {
        if let Some(slot) = self.entries.iter_mut().find(|(id, _)| *id == command) {
            slot.1 = message;
        } else {
            self.entries.push((command, message));
        }
        self
    }

    /// Builder form of [`Self::insert`].
    pub fn with(mut self, command: u32, message: M) -> Self {
        self.insert(command, message);
        self
    }

    /// Number of mappings.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no mapping is stored.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<M: Clone> CommandMap<M> for CommandTable<M> {
    fn message(&self, command: u32) -> Option<M> {
        self.entries
            .iter()
            .find(|(id, _)| *id == command)
            .map(|(_, message)| message.clone())
    }
}

impl<M: Clone> FromIterator<(u32, M)> for CommandTable<M> {
    fn from_iter<I: IntoIterator<Item = (u32, M)>>(iter: I) -> Self {
        let mut table = Self::new();
        for (command, message) in iter {
            table.insert(command, message);
        }
        table
    }
}

/// The per-apply context a factory sees besides the entry.
pub struct FactoryCtx<'a, M> {
    pub palette: &'a Palette,
    /// Client size the entry's rectangle was resolved against.
    pub client: Size,
    /// The application's command table, when the registry carries one.
    pub commands: Option<&'a dyn CommandMap<M>>,
}

impl<M> FactoryCtx<'_, M> {
    /// Resolve an entry command to its message, if the registry can.
    pub fn message(&self, command: Option<u32>) -> Option<M> {
        self.commands?.message(command?)
    }
}

/// One type factory: build a widget from the entry it creates.
pub type Factory<M> =
    dyn Fn(&WidgetSpec<'_>, &FactoryCtx<'_, M>) -> Result<Box<dyn Widget<M>>, FactoryError>;

/// Type name → factory, plus the optional command table, installed on a
/// [`crate::Ui`] with `Ui::set_widget_registry`.
pub struct WidgetRegistry<M> {
    types: Vec<(&'static str, Box<Factory<M>>)>,
    commands: Option<Box<dyn CommandMap<M>>>,
}

impl<M> WidgetRegistry<M> {
    /// Registered type names, in registration order (the debug form lists
    /// them).
    pub fn type_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.types.iter().map(|(name, _)| *name)
    }

    /// Whether a command table is installed (the debug form reports it).
    pub fn has_commands(&self) -> bool {
        self.commands.is_some()
    }
}

impl<M: 'static> Default for WidgetRegistry<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: 'static> WidgetRegistry<M> {
    /// An empty registry: a document's `type` entries are `xml.type.unknown`.
    pub fn new() -> Self {
        Self {
            types: Vec::new(),
            commands: None,
        }
    }

    /// The library's standard types (see [`STANDARD_TYPES`]).
    ///
    /// `toggle` and `slider` report their command on every value change, so
    /// they require `M: Clone`; register your own factories for other message
    /// shapes.
    pub fn standard() -> Self
    where
        M: Clone,
    {
        let mut registry = Self::new();
        register_standard(&mut registry);
        registry
    }

    /// Register (or replace) one type name. Names are the document's
    /// `type="…"` vocabulary; `x-*`/`vendor.type` names are the application's.
    pub fn register(
        &mut self,
        type_name: &'static str,
        factory: impl Fn(&WidgetSpec<'_>, &FactoryCtx<'_, M>) -> Result<Box<dyn Widget<M>>, FactoryError>
            + 'static,
    ) {
        if let Some(existing) = self
            .types
            .iter_mut()
            .find(|(name, _)| *name == type_name)
        {
            existing.1 = Box::new(factory);
        } else {
            self.types.push((type_name, Box::new(factory)));
        }
    }

    /// Set the command table a created interactive widget resolves against.
    pub fn set_commands(&mut self, commands: impl CommandMap<M> + 'static) {
        self.commands = Some(Box::new(commands));
    }

    /// Whether a type name is registered.
    pub fn has_type(&self, type_name: &str) -> bool {
        self.types.iter().any(|(name, _)| *name == type_name)
    }

    #[cfg(any(feature = "layout-xml", feature = "layout-compiled"))]
    pub(crate) fn factory(&self, type_name: &str) -> Option<&Factory<M>> {
        self.types
            .iter()
            .find(|(name, _)| *name == type_name)
            .map(|(_, factory)| factory.as_ref())
    }

    #[cfg(any(feature = "layout-xml", feature = "layout-compiled"))]
    pub(crate) fn commands(&self) -> Option<&dyn CommandMap<M>> {
        self.commands.as_deref()
    }
}

/// The type names [`WidgetRegistry::standard`] registers, one per documented
/// widget in the catalog.
///
/// The file supplies the actual label/text/value through the normal content
/// pass; interactive types also need a `command` that the registry resolves
/// through its command table. Names are the document's `type="…"` vocabulary.
pub const STANDARD_TYPES: &[&str] = &[
    // content
    "label",
    "icon",
    "badge",
    "divider",
    "avatar",
    "kbd",
    "copyable-text",
    "marquee-text",
    "rich-text",
    // inputs
    "checkbox",
    "radio-button",
    "radio-group",
    "search-box",
    "text-edit",
    "number-input",
    "combo-box",
    "multi-select-list",
    // controls
    "button",
    "toggle",
    "segmented",
    "steps",
    "tag-group",
    "tabs",
    "slider",
    "progress",
    "pager",
    "color-swatch",
    // pickers
    "color-picker",
    "date-picker",
    "time-picker",
    // data
    "sparkline",
    "level-meter",
    "gauge",
    "rating-stars",
    "list-view",
    "table",
    "tree-view",
    "property-grid",
    // navigation
    "accordion",
    "breadcrumb",
    "nav-rail",
    "splitter",
    // feedback
    "spinner",
    "progress-ring",
    "banner",
    "tooltip-card",
    "scrim",
    "toast",
    // display
    "card",
    "group-box",
    "stat-card",
    "empty-state",
    "section-title",
    // player
    "waveform-seek-bar",
    "playback-transport",
    "cover-wall",
    "playlist-view",
    // chrome
    "menu-bar",
    "menu-button",
    "split-button",
    "toolbar",
    "status-bar",
    "ribbon",
    // overlay and custom
    "popover",
    "custom-widget",
];

/// The command a standard interactive factory needs, reported when the entry
/// has none or the registry has no command table.
const COMMAND: &str = "command";

/// Resolve the entry's `command` to the application message, or report the
/// standard `xml.command.missing` error.
fn command_message<M: Clone>(
    spec: &WidgetSpec<'_>,
    ctx: &FactoryCtx<'_, M>,
) -> Result<M, FactoryError> {
    ctx.message(spec.command).ok_or(FactoryError::Missing(COMMAND))
}

/// Constructors for every standard type.
///
/// Types whose constructor needs an `M`-producing callback (`checkbox`, `tabs`,
/// `menu-bar`, …) resolve it from the entry's `command`, so they report
/// `xml.command.missing` without one. Data containers whose callbacks are
/// optional (`list-view`, `table`, `tree-view`, …) build inert: the file's
/// child lists seed them, and the application can bind interaction after
/// creation. Constructor-only state a document cannot express (a radio group's
/// option count, a number input's range) takes a sane default.
fn register_standard<M: Clone + 'static>(registry: &mut WidgetRegistry<M>) {
    use crate::color::Color;
    use crate::menu::Menu;
    use crate::widgets::{
        Accordion, Avatar, Badge, Banner, BannerKind, Breadcrumb, Button, Card, Checkbox,
        ColorPicker, ColorSwatch, ComboBox, CopyableText, CoverWall, CustomWidget, Date,
        DatePicker, Divider, EmptyState, Gauge, GroupBox, Icon, Kbd, Label, LevelMeter, ListView, MarqueeText,
        MenuBar, MenuButton, MultiSelectList, NavRail, NumberInput, Pager, PlaybackTransport,
        PlaylistView, Popover, ProgressBar, ProgressRing, PropertyGrid, RadioButton, RadioGroup,
        RatingStars, Ribbon, RichText, Scrim, SearchBox, SectionTitle, Segmented, Slider,
        Sparkline, SplitButton, Splitter, Spinner, StatCard, StatusBar, Steps, Table, Tabs, TagGroup, TextEdit,
        Time, TimePicker, Toast, Toggle, Toolbar, TooltipCard, TreeView, WaveformSeekBar,
    };

    // ── content ──────────────────────────────────────────────────────────
    registry.register("label", |spec, _ctx| {
        Ok(Box::new(Label::new(spec.id.name(), "")))
    });
    registry.register("icon", |spec, _ctx| {
        Ok(Box::new(Icon::new(spec.id.name(), ' ')))
    });
    registry.register("badge", |spec, _ctx| {
        Ok(Box::new(Badge::<M>::new(spec.id.name(), "")))
    });
    registry.register("divider", |spec, _ctx| {
        Ok(Box::new(Divider::new(spec.id.name())))
    });
    registry.register("avatar", |spec, _ctx| {
        Ok(Box::new(Avatar::new(spec.id.name(), "")))
    });
    registry.register("kbd", |spec, _ctx| {
        Ok(Box::new(Kbd::new(spec.id.name(), "")))
    });
    registry.register("copyable-text", |spec, _ctx| {
        Ok(Box::new(CopyableText::<M>::new(spec.id.name(), "")))
    });
    registry.register("marquee-text", |spec, _ctx| {
        Ok(Box::new(MarqueeText::new(spec.id.name(), "")))
    });
    registry.register("rich-text", |spec, _ctx| {
        Ok(Box::new(RichText::<M>::new(spec.id.name())))
    });

    // ── inputs ───────────────────────────────────────────────────────────
    registry.register("checkbox", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Checkbox::new(
            spec.id.name(),
            "",
            false,
            move |_| message.clone(),
        )))
    });
    registry.register("radio-button", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(RadioButton::new(spec.id.name(), "", false, move || {
            message.clone()
        })))
    });
    registry.register("radio-group", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(RadioGroup::new(
            spec.id.name(),
            &[],
            0,
            move |_| message.clone(),
        )))
    });
    registry.register("search-box", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(SearchBox::new(
            spec.id.name(),
            "",
            move |_| message.clone(),
        )))
    });
    registry.register("text-edit", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(TextEdit::new(
            spec.id.name(),
            "",
            move |_| message.clone(),
        )))
    });
    registry.register("number-input", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(NumberInput::new(
            spec.id.name(),
            0,
            0..=100,
            move |_| message.clone(),
        )))
    });
    registry.register("combo-box", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(ComboBox::new(
            spec.id.name(),
            &[],
            0,
            move |_| message.clone(),
        )))
    });
    registry.register("multi-select-list", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(MultiSelectList::new(
            spec.id.name(),
            &[],
            move |_| message.clone(),
        )))
    });

    // ── controls ─────────────────────────────────────────────────────────
    registry.register("button", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Button::new(spec.id.name(), "", message)))
    });
    registry.register("toggle", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Toggle::new(
            spec.id.name(),
            "",
            false,
            move |_| message.clone(),
        )))
    });
    registry.register("segmented", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Segmented::new(
            spec.id.name(),
            &[],
            0,
            move |_| message.clone(),
        )))
    });
    registry.register("steps", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Steps::new(spec.id.name(), &[], 0, move |_| message.clone())))
    });
    registry.register("tag-group", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(TagGroup::new(spec.id.name(), &[], move |_| message.clone())))
    });
    registry.register("tabs", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Tabs::new(
            spec.id.name(),
            &[],
            0,
            move |_| message.clone(),
        )))
    });
    registry.register("slider", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Slider::new(
            spec.id.name(),
            0.0,
            0.0..=1.0,
            move |_| message.clone(),
        )))
    });
    registry.register("progress", |spec, _ctx| {
        Ok(Box::new(ProgressBar::new(spec.id.name(), 0.0)))
    });
    registry.register("pager", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Pager::new(
            spec.id.name(),
            0,
            1,
            move |_| message.clone(),
        )))
    });
    registry.register("color-swatch", |spec, _ctx| {
        Ok(Box::new(ColorSwatch::new(
            spec.id.name(),
            Color::new(0, 0, 0),
            "",
        )))
    });

    // ── pickers ──────────────────────────────────────────────────────────
    registry.register("color-picker", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(ColorPicker::new(
            spec.id.name(),
            Color::new(0, 0, 0),
            move |_| message.clone(),
        )))
    });
    registry.register("date-picker", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(DatePicker::new(
            spec.id.name(),
            Date::default(),
            move |_| message.clone(),
        )))
    });
    registry.register("time-picker", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(TimePicker::new(
            spec.id.name(),
            Time::default(),
            move |_| message.clone(),
        )))
    });

    // ── data ─────────────────────────────────────────────────────────────
    registry.register("sparkline", |spec, _ctx| {
        Ok(Box::new(Sparkline::new(spec.id.name(), &[])))
    });
    registry.register("level-meter", |spec, _ctx| {
        Ok(Box::new(LevelMeter::new(spec.id.name(), 0.0)))
    });
    registry.register("gauge", |spec, _ctx| {
        Ok(Box::new(Gauge::new(spec.id.name(), 0.0)))
    });
    registry.register("rating-stars", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(RatingStars::new(
            spec.id.name(),
            5,
            0,
            move |_| message.clone(),
        )))
    });
    registry.register("list-view", |spec, _ctx| {
        Ok(Box::new(ListView::<M>::new(spec.id.name())))
    });
    registry.register("table", |spec, _ctx| {
        Ok(Box::new(Table::<M>::new(spec.id.name())))
    });
    registry.register("tree-view", |spec, _ctx| {
        Ok(Box::new(TreeView::<M>::new(spec.id.name())))
    });
    registry.register("property-grid", |spec, _ctx| {
        Ok(Box::new(PropertyGrid::<M>::new(spec.id.name())))
    });

    // ── navigation ───────────────────────────────────────────────────────
    registry.register("accordion", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Accordion::new(
            spec.id.name(),
            &[],
            move |_, _| message.clone(),
        )))
    });
    registry.register("breadcrumb", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Breadcrumb::new(
            spec.id.name(),
            &[],
            move |_| message.clone(),
        )))
    });
    registry.register("nav-rail", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(NavRail::new(
            spec.id.name(),
            &[],
            0,
            move |_| message.clone(),
        )))
    });
    registry.register("splitter", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Splitter::vertical(
            spec.id.name(),
            move |_| message.clone(),
        )))
    });

    // ── feedback ─────────────────────────────────────────────────────────
    registry.register("spinner", |spec, _ctx| {
        Ok(Box::new(Spinner::new(spec.id.name())))
    });
    registry.register("progress-ring", |spec, _ctx| {
        Ok(Box::new(ProgressRing::new(spec.id.name(), 0.0)))
    });
    registry.register("banner", |spec, _ctx| {
        Ok(Box::new(Banner::<M>::new(
            spec.id.name(),
            BannerKind::Info,
            "",
        )))
    });
    registry.register("tooltip-card", |spec, _ctx| {
        Ok(Box::new(TooltipCard::new(spec.id.name(), "")))
    });
    registry.register("scrim", |spec, _ctx| {
        Ok(Box::new(Scrim::new(spec.id.name())))
    });
    registry.register("toast", |spec, _ctx| {
        Ok(Box::new(Toast::new(spec.id.name())))
    });

    // ── display ──────────────────────────────────────────────────────────
    registry.register("card", |spec, _ctx| {
        Ok(Box::new(Card::new(spec.id.name(), "", "")))
    });
    registry.register("group-box", |spec, _ctx| {
        Ok(Box::new(GroupBox::new(spec.id.name(), "")))
    });
    registry.register("stat-card", |spec, _ctx| {
        Ok(Box::new(StatCard::new(spec.id.name(), "", "")))
    });
    registry.register("empty-state", |spec, _ctx| {
        Ok(Box::new(EmptyState::new(spec.id.name(), "", "")))
    });
    registry.register("section-title", |spec, _ctx| {
        Ok(Box::new(SectionTitle::new(spec.id.name(), "")))
    });

    // ── player ───────────────────────────────────────────────────────────
    registry.register("waveform-seek-bar", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(WaveformSeekBar::new(
            spec.id.name(),
            0.0,
            move |_| message.clone(),
        )))
    });
    registry.register("playback-transport", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(PlaybackTransport::new(
            spec.id.name(),
            move |_| message.clone(),
        )))
    });
    registry.register("cover-wall", |spec, _ctx| {
        Ok(Box::new(CoverWall::<M>::new(spec.id.name())))
    });
    registry.register("playlist-view", |spec, _ctx| {
        Ok(Box::new(PlaylistView::<M>::new(spec.id.name())))
    });

    // ── chrome ───────────────────────────────────────────────────────────
    registry.register("menu-bar", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(MenuBar::new(
            spec.id.name(),
            move |_| message.clone(),
        )))
    });
    registry.register("menu-button", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(MenuButton::new(
            spec.id.name(),
            "",
            Menu::new(),
            move |_| message.clone(),
        )))
    });
    registry.register("split-button", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        let primary = message.clone();
        let command = message;
        Ok(Box::new(SplitButton::new(
            spec.id.name(),
            "",
            Menu::new(),
            move || primary.clone(),
            move |_| command.clone(),
        )))
    });
    registry.register("toolbar", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Toolbar::new(
            spec.id.name(),
            Vec::new(),
            move |_| message.clone(),
        )))
    });
    registry.register("status-bar", |spec, _ctx| {
        Ok(Box::new(StatusBar::new(spec.id.name())))
    });
    registry.register("ribbon", |spec, ctx| {
        let message = command_message(spec, ctx)?;
        Ok(Box::new(Ribbon::new(
            spec.id.name(),
            Vec::new(),
            move |_| message.clone(),
        )))
    });

    // ── overlay and custom ───────────────────────────────────────────────
    registry.register("popover", |spec, _ctx| {
        Ok(Box::new(Popover::<M>::new(spec.id.name())))
    });
    registry.register("custom-widget", |spec, _ctx| {
        Ok(Box::new(CustomWidget::<M>::new(
            spec.id.name(),
            |_, _, _| {},
        )))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Msg {
        Save,
        Quit,
    }

    #[test]
    fn command_table_maps_and_replaces() {
        let mut table = CommandTable::new();
        assert!(table.is_empty());
        table.insert(101, Msg::Save);
        assert_eq!(table.message(101), Some(Msg::Save));
        assert_eq!(table.message(102), None);
        table.insert(101, Msg::Quit);
        assert_eq!(table.message(101), Some(Msg::Quit));
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn command_table_collects_from_pairs() {
        let table: CommandTable<Msg> = vec![(1, Msg::Save), (2, Msg::Quit)]
            .into_iter()
            .collect();
        assert_eq!(table.message(2), Some(Msg::Quit));
        let extended = table.with(3, Msg::Save);
        assert_eq!(extended.len(), 3);
        assert_eq!(extended.message(3), Some(Msg::Save));
    }
}
