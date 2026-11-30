// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! Desktop notifications over D-Bus (`org.freedesktop.Notifications`).
//!
//! Linux has no tray ballast equivalent: a "tray balloon" is an ordinary
//! desktop notification, so `notify` and `show_tray_balloon` share this path.
//! The D-Bus session is optional — a text console, a container or a CI job
//! without a bus simply makes `show` return `false` and the cached failure is
//! not retried on every call.
//!
//! The blocking `zbus` connection owns an executor thread, so the host's
//! X11 poll loop never needs an async runtime.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::Value;

const APP_FALLBACK: &str = "Bamboo Native UI";

/// freedesktop notification urgency (`hints["urgency"]`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Urgency {
    #[default]
    Normal,
    Critical,
}

impl Urgency {
    fn byte(self) -> u8 {
        match self {
            Urgency::Normal => 1,
            Urgency::Critical => 2,
        }
    }
}

/// Lazily connected notification client.
#[derive(Default)]
pub(crate) struct Notifications {
    connection: Option<Connection>,
    /// The session bus was unavailable once; do not retry on every call.
    unavailable: bool,
    /// Previously shown notification ids keyed by the application's
    /// `group:tag` string, so a repeated notification replaces the old one.
    replace: HashMap<String, u32>,
}

impl Notifications {
    fn connection(&mut self) -> Option<&Connection> {
        if self.unavailable {
            return None;
        }
        if self.connection.is_none() {
            match Connection::session() {
                Ok(connection) => self.connection = Some(connection),
                Err(_) => {
                    self.unavailable = true;
                    return None;
                }
            }
        }
        self.connection.as_ref()
    }

    /// Post one notification. `replace_key` (`group:tag`) makes a second
    /// notification update the first in place. Returns the server's id when
    /// the call succeeded.
    pub(crate) fn show(
        &mut self,
        app_name: &str,
        icon: Option<&str>,
        title: &str,
        body: &str,
        urgency: Urgency,
        silent: bool,
        replace_key: Option<&str>,
    ) -> Option<u32> {
        let replaces_id = replace_key
            .and_then(|key| self.replace.get(key).copied())
            .unwrap_or(0);
        let Some(connection) = self.connection() else {
            return None;
        };
        let actions: Vec<&str> = Vec::new();
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("urgency", Value::U8(urgency.byte()));
        if silent {
            hints.insert("suppress-sound", Value::Bool(true));
        }
        if let Some(icon) = icon {
            hints.insert("image-path", Value::from(icon));
        }
        let args = (
            if app_name.is_empty() {
                APP_FALLBACK
            } else {
                app_name
            },
            replaces_id,
            "",
            title,
            body,
            actions,
            hints,
            -1i32,
        );
        let reply = connection.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &args,
        );
        let id = reply
            .ok()
            .and_then(|message| message.body().deserialize::<u32>().ok());
        if let (Some(key), Some(id)) = (replace_key, id) {
            self.replace.insert(key.to_string(), id);
        }
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use zbus::interface;

    #[derive(Clone, Default)]
    struct Mock {
        calls: Arc<Mutex<Vec<(String, String, u32)>>>,
    }

    #[interface(name = "org.freedesktop.Notifications")]
    impl Mock {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            _app_name: String,
            replaces_id: u32,
            _app_icon: String,
            summary: String,
            body: String,
            _actions: Vec<String>,
            _hints: HashMap<String, Value<'_>>,
            _expire_timeout: i32,
        ) -> u32 {
            self.calls
                .lock()
                .unwrap()
                .push((summary, body, replaces_id));
            7
        }
    }

    /// Run a mock notification server for the duration of `f`. Returns
    /// `None` when there is no session bus or the interface name is already
    /// owned by a real notification daemon, so the test skips instead of
    /// failing on a developer desktop.
    fn with_server(f: impl FnOnce(Arc<Mutex<Vec<(String, String, u32)>>>)) {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let mock = Mock::default();
        let calls = mock.calls.clone();
        let server = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.name("org.freedesktop.Notifications"))
            .and_then(|builder| builder.serve_at("/org/freedesktop/Notifications", mock))
            .and_then(|builder| builder.build());
        let Ok(_server) = server else {
            return;
        };
        f(calls);
    }

    /// The two tests below share the process-wide session bus: without this
    /// lock the lazy-connection test can post a `Notify` into the mock's
    /// window and break the call count.
    fn bus_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn notify_reaches_the_session_bus_and_replaces_by_tag() {
        let _serial = bus_lock();
        with_server(|calls| {
            let mut notifications = Notifications::default();
            let first = notifications.show(
                "App",
                None,
                "标题",
                "正文",
                Urgency::Normal,
                true,
                Some("player:now"),
            );
            assert_eq!(first, Some(7));
            let second = notifications.show(
                "App",
                None,
                "标题 2",
                "正文 2",
                Urgency::Critical,
                false,
                Some("player:now"),
            );
            assert_eq!(second, Some(7));
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0].0, "标题");
            assert_eq!(calls[0].2, 0, "the first notification replaces nothing");
            assert_eq!(calls[1].0, "标题 2");
            assert_eq!(calls[1].2, 7, "the tagged one replaces the first");
        });
    }

    #[test]
    fn a_missing_bus_reports_failure_without_panicking() {
        let _serial = bus_lock();
        // Whatever the environment, `show` must return None or Some; a bus is
        // never required. This mostly proves the client is lazy.
        let mut notifications = Notifications::default();
        let _ = notifications.show(
            "App",
            None,
            "t",
            "b",
            Urgency::Normal,
            false,
            None,
        );
        assert!(notifications.unavailable || notifications.connection.is_some());
    }
}
