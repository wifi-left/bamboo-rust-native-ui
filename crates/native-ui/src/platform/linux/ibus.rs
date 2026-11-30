// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! X11 input methods through a direct IBus D-Bus client (P5j).
//!
//! IBus is the default input method of Ubuntu and the protocol GTK's and Qt's
//! IBus modules speak; this module talks it without GTK. One process-wide
//! connection owns the signal pump (IBus signals are addressed by input
//! context object path, so one pump routes every window), and each window
//! creates its own `InputContext` on a `bamboo-ui-ibus` thread. The UI thread
//! sends focus/cursor/key requests through a channel and receives the engine's
//! signals through a queue plus the self-pipe byte that wakes the X11 loop —
//! the same shape as the tray and AT-SPI clients.
//!
//! Only IBus engines are covered (Ubuntu's default). fcitx5's X11 frontend
//! speaks its own protocol, and Wayland uses `zwp_text_input_v3` instead.
//! `IBusText` values are sent as the serialized `(sa{sv}sv)` object IBus
//! expects; incoming values are walked to the text field without trusting the
//! attachment dictionary, so a newer IBus build that adds fields still works.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};

use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedValue, StructureBuilder, Value};
use zbus::MatchRule;

const SERVICE: &str = "org.freedesktop.IBus";
const MAIN_PATH: &str = "/org/freedesktop/IBus";
const BUS_INTERFACE: &str = "org.freedesktop.IBus";
const CONTEXT_INTERFACE: &str = "org.freedesktop.IBus.InputContext";

/// A signal the engine sent, parsed for the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum IbusEvent {
    /// The input context exists; keys can be routed.
    Ready,
    /// No IBus daemon (or no session bus): stay local from now on.
    Unavailable,
    /// `ProcessKeyEvent` answered: the engine consumed the pending key.
    Key { consumed: bool },
    /// A converted result to insert.
    Commit(String),
    /// The composition string changed (`visible` false clears it).
    Preedit {
        text: String,
        cursor: usize,
        visible: bool,
    },
    /// Remove characters around the caret (offset in chars, negative = before).
    DeleteSurrounding { offset: i32, nchars: u32 },
    /// The engine asked for the surrounding text.
    RequireSurrounding,
    /// The user switched the engine on (`true`) or off (`false`).
    Enabled(bool),
}

/// A request the UI thread sends to the context thread.
#[derive(Clone, Debug)]
pub(crate) enum IbusCommand {
    FocusIn,
    FocusOut,
    Reset,
    Cursor { x: i32, y: i32, w: i32, h: i32 },
    ProcessKey { keyval: u32, keycode: u32, state: u32 },
    Surrounding { text: String, cursor: usize, anchor: usize },
}

/// Queue plus the pipe byte that wakes the X11 loop.
struct Shared {
    events: Mutex<VecDeque<IbusEvent>>,
    wake: UnixStream,
}

impl Shared {
    fn push(&self, event: IbusEvent) {
        if let Ok(mut events) = self.events.lock() {
            events.push_back(event);
        }
        let mut wake = &self.wake;
        let _ = wake.write(&[1u8]);
    }

    fn drain(&self) -> Vec<IbusEvent> {
        self.events
            .lock()
            .map(|mut events| events.drain(..).collect())
            .unwrap_or_default()
    }
}

/// The process-wide IBus connection and signal pump.
struct Bus {
    connection: Arc<Connection>,
    /// Input context object path → the window queue that owns it.
    contexts: Arc<Mutex<HashMap<String, Arc<Shared>>>>,
    /// False once the pump's stream ended (the daemon dropped the connection).
    alive: Arc<AtomicBool>,
}

/// The process-wide bus, created on first use. A failed connection is not
/// cached, so a window created later retries.
fn bus() -> Option<Arc<Bus>> {
    static BUS: Mutex<Weak<Bus>> = Mutex::new(Weak::new());
    let mut slot = BUS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(bus) = slot.upgrade() {
        if bus.alive.load(Ordering::Relaxed) {
            return Some(bus);
        }
    }
    let connection = Arc::new(Connection::session().ok()?);
    let contexts: Arc<Mutex<HashMap<String, Arc<Shared>>>> = Arc::new(Mutex::new(HashMap::new()));
    let alive = Arc::new(AtomicBool::new(true));
    let bus = Arc::new(Bus {
        connection,
        contexts,
        alive,
    });
    // The pump keeps the bus alive for the process, so later windows reuse
    // the same connection (and one pump) instead of starting another.
    let pump_bus = bus.clone();
    let pump = std::thread::Builder::new()
        .name("bamboo-ui-ibus-pump".to_string())
        .spawn(move || {
            let Ok(rule) = MatchRule::builder()
                .msg_type(MessageType::Signal)
                .interface(CONTEXT_INTERFACE)
                .map(|builder| builder.build())
            else {
                pump_bus.alive.store(false, Ordering::Relaxed);
                return;
            };
            if let Ok(messages) =
                MessageIterator::for_match_rule(rule, &pump_bus.connection, None)
            {
                for message in messages {
                    let Ok(message) = message else { break };
                    let Some((path, event)) = parse_signal(&message) else {
                        continue;
                    };
                    let queue = pump_bus
                        .contexts
                        .lock()
                        .ok()
                        .and_then(|contexts| contexts.get(&path).cloned());
                    if let Some(queue) = queue {
                        queue.push(event);
                    }
                }
            }
            pump_bus.alive.store(false, Ordering::Relaxed);
        })
        .ok()?;
    drop(pump);
    *slot = Arc::downgrade(&bus);
    Some(bus)
}

/// IBus's `state` word: the X11 modifier mask in the low 8 bits (Shift=1,
/// Lock=2, Control=4, Mod1=8, Mod2=16, Mod3=32, Mod4=64, Mod5=128).
pub(crate) fn modifier_state(mask: u16) -> u32 {
    (mask & 0xff) as u32
}

/// Walk an `IBusText` value to its text field: the serialized object is
/// `(s "IBusText", a{sv} attachments, s text, v attributes)`; a variant
/// wrapper is transparent.
fn ibus_text(value: &Value<'_>) -> Option<String> {
    match value {
        Value::Value(inner) => ibus_text(inner),
        Value::Str(text) => Some(text.to_string()),
        Value::Structure(structure) => {
            let fields = structure.fields();
            if let Some(Value::Str(id)) = fields.first() {
                if id.as_str() == "IBusText" {
                    // (type id, attachments, text, attributes)
                    return fields.get(2).and_then(|field| match field {
                        Value::Str(text) => Some(text.to_string()),
                        other => ibus_text(other),
                    });
                }
            }
            fields.iter().find_map(ibus_text)
        }
        Value::Array(array) => array.iter().find_map(ibus_text),
        Value::Dict(dict) => dict
            .iter()
            .find_map(|(key, value)| ibus_text(key).or_else(|| ibus_text(value))),
        _ => None,
    }
}

/// A serialized `IBusText` inside the `v` argument of `SetSurroundingText`.
fn text_value(text: &str) -> Value<'static> {
    let mut attributes = StructureBuilder::new();
    attributes.push_value(Value::from("IBusAttrList"));
    attributes.push_value(Value::from(HashMap::<String, OwnedValue>::new()));
    attributes.push_value(Value::from(Vec::<OwnedValue>::new()));
    let attributes = Value::Value(Box::new(Value::Structure(attributes.build())));

    let mut object = StructureBuilder::new();
    object.push_value(Value::from("IBusText"));
    object.push_value(Value::from(HashMap::<String, OwnedValue>::new()));
    object.push_value(Value::from(text.to_string()));
    object.push_value(attributes);
    Value::Value(Box::new(Value::Structure(object.build())))
}

/// Parse one signal into the event the UI thread cares about, with the input
/// context path it came from.
fn parse_signal(message: &zbus::Message) -> Option<(String, IbusEvent)> {
    let header = message.header();
    let path = header.path()?.to_string();
    let member = header.member()?.as_str();
    let body = message.body();
    let event = match member {
        "CommitText" => {
            let (value,): (Value<'_>,) = body.deserialize().ok()?;
            IbusEvent::Commit(ibus_text(&value)?)
        }
        "UpdatePreeditText" => {
            let (value, cursor, visible): (Value<'_>, u32, bool) = body.deserialize().ok()?;
            IbusEvent::Preedit {
                text: ibus_text(&value).unwrap_or_default(),
                cursor: cursor as usize,
                visible,
            }
        }
        "UpdatePreeditTextWithMode" => {
            let (value, cursor, visible, _mode): (Value<'_>, u32, bool, u32) =
                body.deserialize().ok()?;
            IbusEvent::Preedit {
                text: ibus_text(&value).unwrap_or_default(),
                cursor: cursor as usize,
                visible,
            }
        }
        "HidePreeditText" => IbusEvent::Preedit {
            text: String::new(),
            cursor: 0,
            visible: false,
        },
        "DeleteSurroundingText" => {
            let (offset, nchars): (i32, u32) = body.deserialize().ok()?;
            IbusEvent::DeleteSurrounding { offset, nchars }
        }
        "RequireSurroundingText" => IbusEvent::RequireSurrounding,
        "Enabled" => IbusEvent::Enabled(true),
        "Disabled" => IbusEvent::Enabled(false),
        // `ForwardKeyEvent` needs no handling: a key the engine does not
        // consume is reported by `ProcessKeyEvent` returning false.
        _ => return None,
    };
    Some((path, event))
}

/// One window's IBus handle: the context thread's command channel and the
/// signal queue. Created per window; the process-wide connection is shared.
pub(crate) struct Ibus {
    shared: Option<Arc<Shared>>,
    commands: Option<Sender<IbusCommand>>,
    ready: bool,
    engine: bool,
    focused: bool,
}

impl Ibus {
    /// Start the context thread. `wake`'s write end is duplicated for this
    /// window's queue.
    pub(crate) fn start(wake: UnixStream) -> Self {
        let shared = Arc::new(Shared {
            events: Mutex::new(VecDeque::new()),
            wake,
        });
        let (tx, rx) = mpsc::channel();
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("bamboo-ui-ibus".to_string())
            .spawn(move || run_client(thread_shared, rx));
        if spawned.is_err() {
            shared.push(IbusEvent::Unavailable);
            return Self {
                shared: Some(shared),
                commands: None,
                ready: false,
                engine: true,
                focused: false,
            };
        }
        Self {
            shared: Some(shared),
            commands: Some(tx),
            ready: false,
            engine: true,
            focused: false,
        }
    }

    /// An inactive handle: hosts and windows that opt out of the input method.
    pub(crate) fn inactive() -> Self {
        Self {
            shared: None,
            commands: None,
            ready: false,
            engine: true,
            focused: false,
        }
    }

    pub(crate) fn drain(&self) -> Vec<IbusEvent> {
        self.shared
            .as_ref()
            .map(|shared| shared.drain())
            .unwrap_or_default()
    }

    /// Whether the input context exists.
    pub(crate) fn ready(&self) -> bool {
        self.ready
    }

    /// Whether a key can be routed to the engine right now.
    pub(crate) fn routes(&self) -> bool {
        self.ready && self.engine
    }

    pub(crate) fn set_ready(&mut self, ready: bool) {
        self.ready = ready;
        if !ready {
            self.focused = false;
        }
    }

    pub(crate) fn set_engine(&mut self, enabled: bool) {
        self.engine = enabled;
    }

    pub(crate) fn focused(&self) -> bool {
        self.focused
    }

    pub(crate) fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Send a request to the context thread. False when the input method is
    /// not running, so the caller can handle the event locally.
    pub(crate) fn send(&self, command: IbusCommand) -> bool {
        let Some(commands) = &self.commands else {
            return false;
        };
        commands.send(command).is_ok()
    }
}

impl Drop for Ibus {
    fn drop(&mut self) {
        // Dropping the sender ends the context thread (it unregisters the
        // signal route on the way out); the shared connection lives on.
        self.commands = None;
    }
}

/// The context thread: create the input context, register its signal route,
/// then serve commands until the window drops.
fn run_client(shared: Arc<Shared>, rx: Receiver<IbusCommand>) {
    let Some(bus) = bus() else {
        shared.push(IbusEvent::Unavailable);
        return;
    };
    let connection = bus.connection.clone();
    let client_name = format!("bamboo-native-ui-{}", std::process::id());
    let context = context_path(&connection, &client_name);
    let Some(path) = context else {
        shared.push(IbusEvent::Unavailable);
        return;
    };
    if let Ok(mut contexts) = bus.contexts.lock() {
        contexts.insert(path.clone(), shared.clone());
    }
    shared.push(IbusEvent::Ready);

    for command in rx {
        match command {
            IbusCommand::FocusIn => call(&connection, &path, "FocusIn", &()),
            IbusCommand::FocusOut => call(&connection, &path, "FocusOut", &()),
            IbusCommand::Reset => call(&connection, &path, "Reset", &()),
            IbusCommand::Cursor { x, y, w, h } => {
                call(&connection, &path, "SetCursorLocation", &(x, y, w, h));
            }
            IbusCommand::Surrounding {
                text,
                cursor,
                anchor,
            } => {
                call(
                    &connection,
                    &path,
                    "SetSurroundingText",
                    &(text_value(&text), cursor as u32, anchor as u32),
                );
            }
            IbusCommand::ProcessKey {
                keyval,
                keycode,
                state,
            } => {
                let consumed = connection
                    .call_method(
                        Some(SERVICE),
                        path.as_str(),
                        Some(CONTEXT_INTERFACE),
                        "ProcessKeyEvent",
                        &(keyval, keycode, state),
                    )
                    .ok()
                    .and_then(|reply| reply.body().deserialize::<bool>().ok())
                    .unwrap_or(false);
                shared.push(IbusEvent::Key { consumed });
            }
        }
    }
    if let Ok(mut contexts) = bus.contexts.lock() {
        contexts.remove(&path);
    }
}

fn context_path(connection: &Connection, client_name: &str) -> Option<String> {
    let reply = connection
        .call_method(
            Some(SERVICE),
            MAIN_PATH,
            Some(BUS_INTERFACE),
            "CreateInputContext",
            &(client_name,),
        )
        .ok()?;
    let path: zbus::zvariant::OwnedObjectPath = reply.body().deserialize().ok()?;
    Some(path.to_string())
}

fn call<B>(connection: &Connection, path: &str, method: &str, body: &B)
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let _ = connection.call_method(
        Some(SERVICE),
        path,
        Some(CONTEXT_INTERFACE),
        method,
        body,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use zbus::interface;
    use zbus::zvariant::OwnedObjectPath;

    #[test]
    fn a_serialized_ibus_text_round_trips() {
        let value = text_value("中文");
        assert_eq!(ibus_text(&value), Some("中文".to_string()));
        // A bare string still reads (a permissive daemon).
        assert_eq!(ibus_text(&Value::from("x")), Some("x".to_string()));
    }

    #[test]
    fn the_state_word_keeps_only_the_modifier_bits() {
        assert_eq!(modifier_state(0), 0);
        assert_eq!(modifier_state(0x0001), 1);
        assert_eq!(modifier_state(0x0404), 4, "Control survives, button bits drop");
        assert_eq!(modifier_state(0x10c0), 0xc0, "Mod3/Mod4 survive");
    }

    #[test]
    fn engine_state_and_routing() {
        let mut ibus = Ibus::inactive();
        assert!(!ibus.routes());
        ibus.set_ready(true);
        assert!(ibus.routes());
        ibus.set_engine(false);
        assert!(!ibus.routes());
        ibus.set_engine(true);
        ibus.set_ready(false);
        assert!(!ibus.routes());
    }

    #[derive(Clone, Default)]
    struct MockBus;

    #[interface(name = "org.freedesktop.IBus")]
    impl MockBus {
        #[zbus(name = "CreateInputContext")]
        fn create_input_context(&self, client_name: String) -> OwnedObjectPath {
            assert!(!client_name.is_empty());
            OwnedObjectPath::try_from("/org/freedesktop/IBus/InputContext_1").expect("path")
        }
    }

    #[derive(Clone, Default)]
    struct MockContext {
        keys: Arc<Mutex<Vec<(u32, u32, u32)>>>,
    }

    #[interface(name = "org.freedesktop.IBus.InputContext")]
    impl MockContext {
        #[zbus(name = "ProcessKeyEvent")]
        fn process_key_event(&self, keyval: u32, keycode: u32, state: u32) -> bool {
            self.keys.lock().unwrap().push((keyval, keycode, state));
            // Consume 'n' (0x6e), forward everything else.
            keyval == 0x6e
        }

        fn focus_in(&self) {}
        fn focus_out(&self) {}
        fn reset(&self) {}
        fn set_cursor_location(&self, _x: i32, _y: i32, _w: i32, _h: i32) {}
        fn set_surrounding_text(&self, _text: Value<'_>, _cursor: u32, _anchor: u32) {}
    }

    fn wait_for(ibus: &Ibus, want: fn(&IbusEvent) -> bool) -> Option<IbusEvent> {
        for _ in 0..400 {
            for event in ibus.drain() {
                if want(&event) {
                    return Some(event);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// A full round trip against a mock IBus daemon: context creation,
    /// `ProcessKeyEvent` both ways, and the engine's signals.
    #[test]
    fn the_context_round_trip_routes_keys_and_signals() {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let keys = Arc::new(Mutex::new(Vec::new()));
        let context = MockContext { keys: keys.clone() };
        let bus_mock = MockBus::default();
        let server = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.name(SERVICE))
            .and_then(|builder| builder.serve_at(MAIN_PATH, bus_mock))
            .and_then(|builder| {
                builder.serve_at("/org/freedesktop/IBus/InputContext_1", context)
            })
            .and_then(|builder| builder.build());
        let Ok(_server) = server else {
            // A real IBus daemon owns the name on this desktop: skip.
            return;
        };
        // The process-wide bus may have been created by an earlier test (or a
        // real daemon); if it cannot create a context, this test is moot.
        let (read, write) = UnixStream::pair().expect("pipe");
        read.set_nonblocking(true).expect("nonblocking");
        write.set_nonblocking(true).expect("nonblocking");
        let mut ibus = Ibus::start(write);
        let Some(event) = wait_for(&ibus, |event| {
            matches!(event, IbusEvent::Ready | IbusEvent::Unavailable)
        }) else {
            return;
        };
        if event == IbusEvent::Unavailable {
            return;
        }
        ibus.set_ready(true);

        // The engine consumes 'n' and forwards 'a'.
        assert!(ibus.send(IbusCommand::ProcessKey {
            keyval: 0x6e,
            keycode: 24,
            state: 0,
        }));
        assert_eq!(
            wait_for(&ibus, |event| matches!(event, IbusEvent::Key { .. })),
            Some(IbusEvent::Key { consumed: true })
        );
        assert!(ibus.send(IbusCommand::ProcessKey {
            keyval: 0x61,
            keycode: 38,
            state: 0,
        }));
        assert_eq!(
            wait_for(&ibus, |event| matches!(event, IbusEvent::Key { .. })),
            Some(IbusEvent::Key { consumed: false })
        );
        let keys = keys.lock().unwrap().clone();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0], (0x6e, 24, 0));
        assert_eq!(keys[1], (0x61, 38, 0));

        // Signals from the engine arrive with their text fields parsed.
        let path = "/org/freedesktop/IBus/InputContext_1";
        let sender = Connection::session().expect("signal sender");
        sender
            .emit_signal(
                None::<&str>,
                path,
                CONTEXT_INTERFACE,
                "UpdatePreeditText",
                &(text_value("nihao"), 5u32, true),
            )
            .expect("preedit");
        assert_eq!(
            wait_for(&ibus, |event| matches!(event, IbusEvent::Preedit { .. })),
            Some(IbusEvent::Preedit {
                text: "nihao".to_string(),
                cursor: 5,
                visible: true,
            })
        );
        sender
            .emit_signal(
                None::<&str>,
                path,
                CONTEXT_INTERFACE,
                "CommitText",
                &(text_value("你好"),),
            )
            .expect("commit");
        assert_eq!(
            wait_for(&ibus, |event| matches!(event, IbusEvent::Commit(_))),
            Some(IbusEvent::Commit("你好".to_string()))
        );
        sender
            .emit_signal(None::<&str>, path, CONTEXT_INTERFACE, "Disabled", &())
            .expect("disabled");
        assert_eq!(
            wait_for(&ibus, |event| matches!(event, IbusEvent::Enabled(_))),
            Some(IbusEvent::Enabled(false))
        );
    }
}
