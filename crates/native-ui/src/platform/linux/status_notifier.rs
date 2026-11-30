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
//! The menu is not exposed through `com.canonical.dbusmenu` yet: a right click
//! reports [`crate::tray::TrayAction::RightClick`] so the application can show
//! its own menu. The protocol also has no double click or keyboard select, so
//! those actions never arrive on Linux.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::interface;

use crate::tray::{TrayAction, TrayEvent, TrayIcon, TrayImage};

const INTERFACE: &str = "org.kde.StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// The spec's "no menu" object path.
const NO_MENU: &str = "/NO_DBUSMENU";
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
        NO_MENU.to_string()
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
            for signal in ["NewIcon", "NewTitle", "NewToolTip", "NewStatus"] {
                let _ = connection.emit_signal(None::<&str>, item.path.as_str(), INTERFACE, signal, &());
            }
            return self.watcher;
        }
        let path = path_for(id);
        let data = Arc::new(Mutex::new(data));
        let item = Item {
            icon: id,
            id_text: id_text(app_id, id),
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
        self.items.insert(id, ItemRef { path: path.clone(), data });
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
        assert_eq!(item.menu(), NO_MENU);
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
        let tray = TrayIcon::new("Bamboo");
        assert!(notifier.set(0, &tray, 7, "App"));
        assert!(notifier.visible());
        assert_eq!(items.lock().unwrap().as_slice(), ["/StatusNotifierItem"]);
        assert!(notifier.remove(0));
        assert!(!notifier.visible());
    }
}
