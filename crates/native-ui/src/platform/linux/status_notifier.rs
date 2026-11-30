// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! StatusNotifierItem tray icons over D-Bus.
//!
//! Linux has no `NOTIFYICONDATAW`; the freedesktop status-notifier protocol
//! splits the job between a **watcher** (the shell's tray host) and per-icon
//! **items**. Each icon id is served as an `org.kde.StatusNotifierItem` object
//! and registered with `org.kde.StatusNotifierWatcher`. The watcher calls
//! `Activate`/`SecondaryActivate`/`ContextMenu` back on the item; those calls
//! arrive on the zbus thread and are queued for the UI thread, which is woken
//! through a self-pipe (the X11 loop polls it next to its socket).
//!
//! The icon's [`TrayIcon::menu`] is served as a `com.canonical.dbusmenu`
//! object next to the item, so the shell draws the menu itself; a chosen item
//! arrives as [`crate::tray::TrayEvent::Command`]. Clicks call
//! `Activate`/`SecondaryActivate`/`ContextMenu`; the protocol has no double
//! click or keyboard select, so those actions never arrive on Linux.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::interface;
use zbus::zvariant::Value;

use crate::menu::{Menu, MenuEntry};
use crate::tray::{TrayAction, TrayEvent, TrayIcon, TrayImage};

const INTERFACE: &str = "org.kde.StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const MENU_INTERFACE: &str = "com.canonical.dbusmenu";
/// Fallback theme icon when the application did not provide a file.
const DEFAULT_ICON: &str = "audio-x-generic";

/// Queue plus the pipe byte that wakes the X11 loop.
pub(crate) struct Shared {
    events: Mutex<VecDeque<TrayEvent>>,
    wake: UnixStream,
}

impl Shared {
    fn push(&self, event: TrayEvent) {
        if let Ok(mut events) = self.events.lock() {
            events.push_back(event);
        }
        // Non-blocking: a full pipe already means the loop will wake.
        let mut wake = &self.wake;
        let _ = wake.write(&[1u8]);
    }

    pub(crate) fn drain(&self) -> Vec<TrayEvent> {
        self.events
            .lock()
            .map(|mut events| events.drain(..).collect())
            .unwrap_or_default()
    }
}

/// What a served item exposes; replaced in place when the application updates
/// the icon.
#[derive(Clone, Default)]
struct IconData {
    title: String,
    tooltip: String,
    icon_name: String,
    icon_theme_path: String,
    window_id: i32,
}

struct Item {
    icon: u32,
    id_text: String,
    menu_path: String,
    data: Arc<Mutex<IconData>>,
    shared: Arc<Shared>,
}

impl Item {
    fn with_data<R>(&self, f: impl FnOnce(&IconData) -> R) -> R {
        let data = self
            .data
            .lock()
            .map(|data| data.clone())
            .unwrap_or_default();
        f(&data)
    }

    fn report(&self, action: TrayAction) {
        self.shared.push(TrayEvent::Action {
            icon: self.icon,
            action,
        });
    }
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property, name = "Category")]
    fn category(&self) -> String {
        "ApplicationStatus".to_string()
    }

    #[zbus(property, name = "Id")]
    fn item_id(&self) -> String {
        self.id_text.clone()
    }

    #[zbus(property, name = "Title")]
    fn item_title(&self) -> String {
        self.with_data(|data| data.title.clone())
    }

    #[zbus(property, name = "Status")]
    fn status(&self) -> String {
        "Active".to_string()
    }

    #[zbus(property, name = "IconName")]
    fn icon_name(&self) -> String {
        self.with_data(|data| data.icon_name.clone())
    }

    #[zbus(property, name = "IconThemePath")]
    fn icon_theme_path(&self) -> String {
        self.with_data(|data| data.icon_theme_path.clone())
    }

    #[zbus(property, name = "IconPixmap")]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        Vec::new()
    }

    #[zbus(property, name = "ToolTip")]
    fn tooltip(&self) -> (String, Vec<(i32, i32, Vec<u8>)>, String, String) {
        self.with_data(|data| {
            (
                String::new(),
                Vec::new(),
                data.title.clone(),
                data.tooltip.clone(),
            )
        })
    }

    #[zbus(property, name = "Menu")]
    fn menu(&self) -> String {
        self.menu_path.clone()
    }

    #[zbus(property, name = "ItemIsMenu")]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property, name = "WindowId")]
    fn window_id(&self) -> i32 {
        self.with_data(|data| data.window_id)
    }

    #[zbus(name = "Activate")]
    fn activate(&self, _x: i32, _y: i32) {
        self.report(TrayAction::Click);
    }

    #[zbus(name = "SecondaryActivate")]
    fn secondary_activate(&self, _x: i32, _y: i32) {
        self.report(TrayAction::MiddleClick);
    }

    #[zbus(name = "ContextMenu")]
    fn context_menu(&self, _x: i32, _y: i32) {
        self.report(TrayAction::RightClick);
    }

    #[zbus(name = "Scroll")]
    fn scroll(&self, _delta: i32, _orientation: String) {}
}

struct ItemRef {
    path: String,
    data: Arc<Mutex<IconData>>,
    menu_path: String,
    menu: Arc<Mutex<TrayMenu>>,
}

/// The icon's current menu and its DBusMenu revision.
struct TrayMenu {
    menu: Menu,
    revision: u32,
}

/// A flattened menu: the nested layout plus lookup tables for every
/// id-addressed DBusMenu method.
struct LayoutSnapshot {
    revision: u32,
    children: Vec<Value<'static>>,
    props: HashMap<i32, HashMap<String, Value<'static>>>,
    commands: HashMap<i32, u32>,
    submenus: HashMap<i32, Menu>,
}

fn snapshot(model: &TrayMenu) -> LayoutSnapshot {
    let mut props = HashMap::new();
    let mut commands = HashMap::new();
    let mut submenus = HashMap::new();
    let mut next = 1i32;
    let children = collect(
        &model.menu,
        &mut next,
        &mut props,
        &mut commands,
        &mut submenus,
    );
    LayoutSnapshot {
        revision: model.revision,
        children,
        props,
        commands,
        submenus,
    }
}

fn collect(
    menu: &Menu,
    next: &mut i32,
    props: &mut HashMap<i32, HashMap<String, Value<'static>>>,
    commands: &mut HashMap<i32, u32>,
    submenus: &mut HashMap<i32, Menu>,
) -> Vec<Value<'static>> {
    let mut children = Vec::new();
    for entry in menu.entries() {
        let id = *next;
        *next += 1;
        let nested = match entry {
            MenuEntry::Separator => Vec::new(),
            MenuEntry::Item(item) => {
                commands.insert(id, item.command());
                Vec::new()
            }
            MenuEntry::Submenu(submenu) => {
                submenus.insert(id, submenu.menu().clone());
                collect(submenu.menu(), next, props, commands, submenus)
            }
        };
        // The layout and the id-addressed methods each own a map; `Value` is
        // not cloneable, so the properties are built twice (cheap).
        props.insert(id, entry_props(entry));
        children.push(Value::new((id, entry_props(entry), nested)));
    }
    children
}

fn entry_props(entry: &MenuEntry) -> HashMap<String, Value<'static>> {
    let mut properties = HashMap::new();
    match entry {
        MenuEntry::Separator => {
            properties.insert("type".to_string(), Value::from("separator"));
        }
        MenuEntry::Item(item) => {
            properties.insert("label".to_string(), Value::from(item.label().to_string()));
            properties.insert("enabled".to_string(), Value::from(!item.is_disabled()));
            properties.insert("visible".to_string(), Value::from(true));
            properties.insert("type".to_string(), Value::from("standard"));
            if item.is_checked() {
                properties.insert("toggle-type".to_string(), Value::from("checkmark"));
                properties.insert("toggle-state".to_string(), Value::from(1i32));
            }
            if let Some(shortcut) = item.shortcut_text() {
                properties.insert(
                    "shortcut".to_string(),
                    Value::new(vec![vec![shortcut.to_string()]]),
                );
            }
        }
        MenuEntry::Submenu(submenu) => {
            properties.insert("label".to_string(), Value::from(submenu.label().to_string()));
            properties.insert("enabled".to_string(), Value::from(!submenu.is_disabled()));
            properties.insert("children-display".to_string(), Value::from("submenu"));
        }
    }
    properties
}

/// The `com.canonical.dbusmenu` object serving one icon's [`Menu`].
struct MenuService {
    icon: u32,
    shared: Arc<Shared>,
    model: Arc<Mutex<TrayMenu>>,
}

#[interface(name = "com.canonical.dbusmenu")]
impl MenuService {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property, name = "TextDirection")]
    fn text_direction(&self) -> String {
        "ltr".to_string()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "normal".to_string()
    }

    #[zbus(property, name = "IconThemePath")]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(name = "GetLayout")]
    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (
        u32,
        (i32, HashMap<String, Value<'static>>, Vec<Value<'static>>),
    ) {
        let snapshot = match self.model.lock() {
            Ok(model) => snapshot(&model),
            Err(_) => return (0, (0, HashMap::new(), Vec::new())),
        };
        let revision = snapshot.revision;
        if parent_id == 0 {
            return (revision, (0, HashMap::new(), snapshot.children));
        }
        let children = snapshot
            .submenus
            .get(&parent_id)
            .map(|menu| {
                let mut props = HashMap::new();
                let mut commands = HashMap::new();
                let mut submenus = HashMap::new();
                let mut next = 1i32;
                collect(
                    menu,
                    &mut next,
                    &mut props,
                    &mut commands,
                    &mut submenus,
                )
            })
            .unwrap_or_default();
        (revision, (parent_id, HashMap::new(), children))
    }

    #[zbus(name = "GetGroupProperties")]
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, Value<'static>>)> {
        let Ok(model) = self.model.lock() else {
            return Vec::new();
        };
        let mut snapshot = snapshot(&model);
        let ids = if ids.is_empty() {
            snapshot.props.keys().copied().collect::<Vec<_>>()
        } else {
            ids
        };
        ids.into_iter()
            .filter_map(|id| snapshot.props.remove(&id).map(|props| (id, props)))
            .collect()
    }

    #[zbus(name = "GetProperty")]
    fn get_property(&self, id: i32, name: String) -> Value<'static> {
        let Ok(model) = self.model.lock() else {
            return Value::from("");
        };
        snapshot(&model)
            .props
            .remove(&id)
            .and_then(|mut props| props.remove(&name))
            .unwrap_or_else(|| Value::from(""))
    }

    #[zbus(name = "Event")]
    fn event(&self, id: i32, event_id: String, _data: Value<'_>, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        let Ok(model) = self.model.lock() else {
            return;
        };
        if let Some(command) = snapshot(&model).commands.get(&id).copied() {
            self.shared.push(TrayEvent::Command {
                icon: self.icon,
                command,
            });
        }
    }

    #[zbus(name = "EventGroup")]
    fn event_group(&self, events: Vec<(i32, String, Value<'_>, u32)>) -> Vec<i32> {
        let mut errors = Vec::new();
        for (id, event_id, data, timestamp) in events {
            if event_id == "clicked" {
                self.event(id, event_id, data, timestamp);
            } else {
                errors.push(id);
            }
        }
        errors
    }

    #[zbus(name = "AboutToShow")]
    fn about_to_show(&self, _id: i32) -> bool {
        true
    }

    #[zbus(name = "AboutToShowGroup")]
    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (ids, Vec::new())
    }
}

/// The window's tray icons (one served object per id).
pub(crate) struct StatusNotifier {
    connection: Option<Connection>,
    shared: Arc<Shared>,
    items: HashMap<u32, ItemRef>,
    /// Whether a watcher accepted at least one registration.
    watcher: bool,
}

impl StatusNotifier {
    pub(crate) fn new(wake: UnixStream) -> Self {
        Self {
            connection: None,
            shared: Arc::new(Shared {
                events: Mutex::new(VecDeque::new()),
                wake,
            }),
            items: HashMap::new(),
            watcher: false,
        }
    }

    pub(crate) fn drain(&self) -> Vec<TrayEvent> {
        self.shared.drain()
    }

    /// Install or update one icon. `false` when the session bus or the
    /// status-notifier watcher is unavailable (the object is still served, so
    /// a watcher that starts later can see it).
    pub(crate) fn set(
        &mut self,
        id: u32,
        tray: &TrayIcon,
        window_id: u32,
        app_id: &str,
    ) -> bool {
        if self.connection.is_none() {
            self.connection = Connection::session().ok();
        }
        let Some(connection) = self.connection.as_ref() else {
            return false;
        };
        let data = icon_data(tray, window_id);
        if let Some(item) = self.items.get(&id) {
            if let Ok(mut current) = item.data.lock() {
                *current = data;
            }
            let mut layout_changed = None;
            if let Ok(mut model) = item.menu.lock() {
                if model.menu != *tray.menu_model() {
                    model.menu = tray.menu_model().clone();
                    model.revision = model.revision.wrapping_add(1).max(1);
                    layout_changed = Some(model.revision);
                }
            }
            for signal in ["NewIcon", "NewTitle", "NewToolTip", "NewStatus"] {
                let _ = connection.emit_signal(None::<&str>, item.path.as_str(), INTERFACE, signal, &());
            }
            if let Some(revision) = layout_changed {
                let _ = connection.emit_signal(
                    None::<&str>,
                    item.menu_path.as_str(),
                    MENU_INTERFACE,
                    "LayoutUpdated",
                    &(revision, 0i32),
                );
            }
            return self.watcher;
        }
        let path = path_for(id);
        let menu_path = format!("{path}/Menu");
        let data = Arc::new(Mutex::new(data));
        let menu = Arc::new(Mutex::new(TrayMenu {
            menu: tray.menu_model().clone(),
            revision: 1,
        }));
        let item = Item {
            icon: id,
            id_text: id_text(app_id, id),
            menu_path: menu_path.clone(),
            data: data.clone(),
            shared: self.shared.clone(),
        };
        if connection
            .object_server()
            .at(path.as_str(), item)
            .is_err()
        {
            return false;
        }
        let service = MenuService {
            icon: id,
            shared: self.shared.clone(),
            model: menu.clone(),
        };
        if connection
            .object_server()
            .at(menu_path.as_str(), service)
            .is_err()
        {
            let _ = connection
                .object_server()
                .remove::<Item, _>(path.as_str());
            return false;
        }
        self.items.insert(
            id,
            ItemRef {
                path: path.clone(),
                data,
                menu_path,
                menu,
            },
        );
        let registered = connection
            .call_method(
                Some(WATCHER),
                WATCHER_PATH,
                Some(WATCHER),
                "RegisterStatusNotifierItem",
                &(path.as_str(),),
            )
            .is_ok();
        self.watcher |= registered;
        registered
    }

    /// Remove one icon. `false` when `id` was not installed.
    pub(crate) fn remove(&mut self, id: u32) -> bool {
        let Some(item) = self.items.remove(&id) else {
            return false;
        };
        if let Some(connection) = self.connection.as_ref() {
            let _ = connection
                .object_server()
                .remove::<Item, _>(item.path.as_str());
            let _ = connection
                .object_server()
                .remove::<MenuService, _>(item.menu_path.as_str());
        }
        if self.items.is_empty() {
            self.watcher = false;
        }
        true
    }

    /// Whether the primary icon (id 0) is visible to a watcher.
    pub(crate) fn visible(&self) -> bool {
        self.watcher && self.items.contains_key(&0)
    }

    #[cfg(test)]
    pub(crate) fn connection_name(&self) -> Option<String> {
        self.connection
            .as_ref()
            .and_then(|connection| connection.unique_name())
            .map(|name| name.to_string())
    }
}

fn path_for(id: u32) -> String {
    if id == 0 {
        "/StatusNotifierItem".to_string()
    } else {
        format!("/StatusNotifierItem/{id}")
    }
}

fn id_text(app_id: &str, id: u32) -> String {
    let app = if app_id.is_empty() {
        "bamboo-native-ui"
    } else {
        app_id
    };
    if id == 0 {
        app.to_string()
    } else {
        format!("{app}-{id}")
    }
}

fn icon_data(tray: &TrayIcon, window_id: u32) -> IconData {
    let tooltip = tray.tooltip_text().to_string();
    let (icon_name, icon_theme_path) = match tray.image() {
        TrayImage::File(path) => {
            let path = std::path::Path::new(path);
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("")
                .to_string();
            let directory = path
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned())
                .unwrap_or_default();
            (name, directory)
        }
        TrayImage::Default => (DEFAULT_ICON.to_string(), String::new()),
    };
    IconData {
        title: tooltip.clone(),
        tooltip,
        icon_name,
        icon_theme_path,
        window_id: window_id as i32,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    fn shared() -> (Arc<Shared>, UnixStream) {
        let (read, wake) = UnixStream::pair().expect("pipe");
        read.set_nonblocking(true).expect("nonblocking");
        wake.set_nonblocking(true).expect("nonblocking");
        (
            Arc::new(Shared {
                events: Mutex::new(VecDeque::new()),
                wake,
            }),
            read,
        )
    }

    fn item(icon: u32) -> (Item, Arc<Shared>, UnixStream) {
        let (shared, read) = shared();
        let item = Item {
            icon,
            id_text: id_text("App", icon),
            menu_path: format!("{}/Menu", path_for(icon)),
            data: Arc::new(Mutex::new(IconData {
                title: "Bamboo".into(),
                tooltip: "正在播放".into(),
                icon_name: "app".into(),
                icon_theme_path: "/tmp/icons".into(),
                window_id: 42,
            })),
            shared: shared.clone(),
        };
        (item, shared, read)
    }

    #[test]
    fn click_methods_queue_the_matching_actions() {
        use std::io::Read;

        let (item, shared, mut read) = item(3);
        item.activate(4, 5);
        item.secondary_activate(0, 0);
        item.context_menu(0, 0);
        let mut buffer = [0u8; 8];
        assert!(
            read.read(&mut buffer).unwrap() > 0,
            "the queue must wake the UI thread"
        );
        assert_eq!(
            shared.drain(),
            vec![
                TrayEvent::Action {
                    icon: 3,
                    action: TrayAction::Click
                },
                TrayEvent::Action {
                    icon: 3,
                    action: TrayAction::MiddleClick
                },
                TrayEvent::Action {
                    icon: 3,
                    action: TrayAction::RightClick
                },
            ]
        );
    }

    #[test]
    fn properties_expose_the_tooltip_and_window() {
        let (item, _shared, _read) = item(0);
        assert_eq!(item.item_title(), "Bamboo");
        assert_eq!(item.icon_name(), "app");
        assert_eq!(item.icon_theme_path(), "/tmp/icons");
        assert_eq!(item.window_id(), 42);
        let (_, pixmaps, title, text) = item.tooltip();
        assert!(pixmaps.is_empty());
        assert_eq!(title, "Bamboo");
        assert_eq!(text, "正在播放");
        assert_eq!(item.menu(), format!("{}/Menu", path_for(0)));
        assert_eq!(item.status(), "Active");
        assert!(!item.item_is_menu());
    }

    #[test]
    fn paths_and_ids_are_stable() {
        assert_eq!(path_for(0), "/StatusNotifierItem");
        assert_eq!(path_for(4), "/StatusNotifierItem/4");
        assert_eq!(id_text("App", 0), "App");
        assert_eq!(id_text("App", 4), "App-4");
        assert_eq!(id_text("", 0), "bamboo-native-ui");
    }

    #[test]
    fn a_file_icon_becomes_a_theme_name_and_directory() {
        let tray = TrayIcon::new("t").icon_file("/opt/app/icons/tray.svg");
        let data = icon_data(&tray, 9);
        assert_eq!(data.icon_name, "tray");
        assert_eq!(data.icon_theme_path, "/opt/app/icons");
        assert_eq!(data.window_id, 9);
        let default = icon_data(&TrayIcon::new("t"), 0);
        assert_eq!(default.icon_name, DEFAULT_ICON);
        assert!(default.icon_theme_path.is_empty());
    }

    fn sample_menu() -> Menu {
        Menu::new()
            .item(10, "显示")
            .separator()
            .checked_item(20, "静音", true)
            .submenu("更多", Menu::new().item(30, "关于"))
    }

    #[test]
    fn the_layout_numbers_items_and_keeps_their_state() {
        let model = TrayMenu {
            menu: sample_menu(),
            revision: 4,
        };
        let snapshot = snapshot(&model);
        assert_eq!(snapshot.revision, 4);
        assert_eq!(snapshot.children.len(), 4);
        assert_eq!(snapshot.commands.get(&1), Some(&10));
        assert_eq!(snapshot.commands.get(&3), Some(&20));
        assert_eq!(snapshot.commands.get(&5), Some(&30));
        let checked = &snapshot.props[&3];
        assert_eq!(
            checked.get("toggle-state"),
            Some(&Value::from(1i32))
        );
        assert_eq!(
            checked.get("toggle-type"),
            Some(&Value::from("checkmark"))
        );
        let more = &snapshot.props[&4];
        assert_eq!(
            more.get("children-display"),
            Some(&Value::from("submenu"))
        );
        assert!(snapshot.submenus.contains_key(&4));
        let separator = &snapshot.props[&2];
        assert_eq!(separator.get("type"), Some(&Value::from("separator")));
    }

    #[test]
    fn a_clicked_menu_item_becomes_a_command_event() {
        let (shared, mut read) = shared();
        let service = MenuService {
            icon: 7,
            shared: shared.clone(),
            model: Arc::new(Mutex::new(TrayMenu {
                menu: sample_menu(),
                revision: 1,
            })),
        };
        service.event(5, "clicked".to_string(), Value::from(""), 0);
        let mut buffer = [0u8; 4];
        assert!(read.read(&mut buffer).unwrap() > 0);
        assert_eq!(
            shared.drain(),
            vec![TrayEvent::Command {
                icon: 7,
                command: 30
            }]
        );
        // A submenu or an unknown id has no command.
        service.event(4, "clicked".to_string(), Value::from(""), 0);
        assert!(shared.drain().is_empty());
        assert!(service.about_to_show(0));
        assert_eq!(service.about_to_show_group(vec![1, 2]), (vec![1, 2], vec![]));
    }

    #[test]
    fn a_missing_watcher_reports_not_visible() {
        let notifier = StatusNotifier::new(shared().1);
        assert!(!notifier.visible());
    }

    /// Serve a mock watcher and check that installing an icon registers its
    /// object path. Skips without a session bus or when a real watcher owns
    /// the name.
    #[test]
    fn installing_an_icon_registers_with_the_watcher() {
        use std::sync::Mutex as StdMutex;

        use zbus::zvariant::OwnedValue;

        #[derive(Clone, Default)]
        struct MockWatcher {
            items: Arc<StdMutex<Vec<String>>>,
        }

        #[interface(name = "org.kde.StatusNotifierWatcher")]
        impl MockWatcher {
            #[zbus(name = "RegisterStatusNotifierItem")]
            fn register_status_notifier_item(&self, service: &str) {
                self.items.lock().unwrap().push(service.to_string());
            }
        }

        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let watcher = MockWatcher::default();
        let items = watcher.items.clone();
        let server = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.name(WATCHER))
            .and_then(|builder| builder.serve_at(WATCHER_PATH, watcher))
            .and_then(|builder| builder.build());
        let Ok(_server) = server else {
            return;
        };
        let (read, wake) = UnixStream::pair().expect("pipe");
        read.set_nonblocking(true).expect("nonblocking");
        wake.set_nonblocking(true).expect("nonblocking");
        let mut notifier = StatusNotifier::new(wake);
        let tray = TrayIcon::new("Bamboo").menu(sample_menu());
        assert!(notifier.set(0, &tray, 7, "App"));
        assert!(notifier.visible());
        assert_eq!(items.lock().unwrap().as_slice(), ["/StatusNotifierItem"]);

        // The menu is served next to the item; a real client can fetch the
        // layout and click an entry.
        let name = notifier.connection_name().expect("unique name");
        let client = zbus::blocking::Connection::session().expect("client");
        let reply = client
            .call_method(
                Some(name.as_str()),
                "/StatusNotifierItem/Menu",
                Some(MENU_INTERFACE),
                "GetLayout",
                &(0i32, -1i32, Vec::<String>::new()),
            )
            .expect("GetLayout");
        assert_eq!(
            reply.body().signature().map(|signature| signature.to_string()),
            Some("u(ia{sv}av)".to_string())
        );
        let (revision, (root, _props, children)): (
            u32,
            (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>),
        ) = reply.body().deserialize().expect("layout body");
        assert!(revision >= 1);
        assert_eq!(root, 0);
        assert_eq!(children.len(), 4);
        client
            .call_method(
                Some(name.as_str()),
                "/StatusNotifierItem/Menu",
                Some(MENU_INTERFACE),
                "Event",
                &(1i32, "clicked", Value::from(""), 0u32),
            )
            .expect("menu event");
        assert_eq!(
            notifier.drain(),
            vec![TrayEvent::Command {
                icon: 0,
                command: 10
            }]
        );
        assert!(notifier.remove(0));
        assert!(!notifier.visible());
    }
}
