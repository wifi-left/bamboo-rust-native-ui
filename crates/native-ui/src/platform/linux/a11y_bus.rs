// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 wifi-left

//! AT-SPI accessibility over D-Bus.
//!
//! Linux screen readers use AT-SPI, which lives on its **own** bus (the
//! address comes from `AT_SPI_BUS_ADDRESS` or `org.a11y.Bus.GetAddress` on the
//! session bus). The application registers its root object with
//! `org.a11y.atspi.Registry` through `org.a11y.atspi.Socket.Embed`; the
//! registry sets `org.a11y.atspi.Application.Id` on it.
//!
//! Served tree: one `org.a11y.atspi.Accessible` + `Component` (+ `Action` and
//! `Value`) object per node of [`crate::Host::a11y_nodes`], under a
//! generation-scoped path so a rebuild can drop the old objects. The host
//! keeps the snapshot in shared memory because the D-Bus methods run on the
//! zbus thread; the UI thread rebuilds it from `a11y_nodes` when
//! [`crate::WindowHandle::a11y_refresh`] was called and computes the screen
//! origin.
//!
//! Actions (`DoAction`, `GrabFocus`, `SetCurrentValue`) are queued and
//! delivered to [`crate::Host::a11y_action`] on the UI thread, woken through a
//! self-pipe. Events, `Text`, relations, attributes and the cache interface
//! are not implemented yet.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::interface;
use zbus::zvariant::OwnedObjectPath;

use crate::a11y::{A11yAction, A11yActionKind, A11yNode, A11yRole};

const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const REGISTRY: &str = "org.a11y.atspi.Registry";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const VALUE: &str = "org.a11y.atspi.Value";
const APPLICATION: &str = "org.a11y.atspi.Application";
const TOOLKIT: &str = "bamboo-native-ui";
const ATSPI_VERSION: &str = "2.1";

/// AT-SPI role numbers (`atspi-common` 0.14 `Role`, `repr(u32)`).
fn role_of(role: A11yRole) -> (u32, &'static str) {
    match role {
        A11yRole::Button => (43, "push button"),
        A11yRole::Toggle => (7, "check box"),
        A11yRole::Slider => (51, "slider"),
        A11yRole::TextField => (79, "entry"),
        A11yRole::NumberField => (52, "spin button"),
        A11yRole::RadioGroup => (39, "panel"),
        A11yRole::TabList => (38, "page tab list"),
        A11yRole::List | A11yRole::MultiSelectList => (31, "list"),
        A11yRole::RadioItem => (44, "radio button"),
        A11yRole::TabItem => (37, "page tab"),
        A11yRole::ListItem => (32, "list item"),
        A11yRole::Tree => (65, "tree"),
        A11yRole::TreeItem => (91, "tree item"),
        A11yRole::Grid => (55, "table"),
        A11yRole::GridCell => (56, "table cell"),
        A11yRole::ColumnHeader => (10, "column header"),
        A11yRole::Heading => (83, "heading"),
        A11yRole::Group => (39, "panel"),
        A11yRole::Separator => (50, "separator"),
        A11yRole::Text => (29, "label"),
        A11yRole::ComboBox => (11, "combo box"),
        A11yRole::ProgressBar => (42, "progress bar"),
        A11yRole::MenuItem => (35, "menu item"),
        A11yRole::Menu => (33, "menu"),
        A11yRole::MenuBar => (34, "menu bar"),
        A11yRole::ToolBar => (63, "tool bar"),
        A11yRole::StatusBar => (54, "status bar"),
    }
}

/// AT-SPI state bit numbers (`atspi-common` 0.14 `State` bitflags).
const STATE_ACTIVE: u32 = 1;
const STATE_CHECKED: u32 = 4;
const STATE_COLLAPSED: u32 = 5;
const STATE_DEFUNCT: u32 = 6;
const STATE_EDITABLE: u32 = 7;
const STATE_ENABLED: u32 = 8;
const STATE_EXPANDABLE: u32 = 9;
const STATE_EXPANDED: u32 = 10;
const STATE_FOCUSABLE: u32 = 11;
const STATE_FOCUSED: u32 = 12;
const STATE_SELECTABLE: u32 = 22;
const STATE_SELECTED: u32 = 23;
const STATE_SENSITIVE: u32 = 24;
const STATE_SHOWING: u32 = 25;
const STATE_VISIBLE: u32 = 30;
const STATE_CHECKABLE: u32 = 41;
const STATE_READ_ONLY: u32 = 43;

fn set_bit(bits: &mut u64, bit: u32, on: bool) {
    if on {
        *bits |= 1u64 << bit;
    }
}

/// `au` state array: low 32 bits, then high 32 bits.
fn state_of(node: &A11yNode) -> Vec<u32> {
    let mut bits = 0u64;
    set_bit(&mut bits, STATE_ACTIVE, node.focused);
    set_bit(&mut bits, STATE_FOCUSED, node.focused);
    set_bit(&mut bits, STATE_FOCUSABLE, node.focusable);
    set_bit(&mut bits, STATE_ENABLED, node.enabled);
    set_bit(&mut bits, STATE_SENSITIVE, node.enabled);
    set_bit(&mut bits, STATE_SHOWING, !node.offscreen);
    set_bit(&mut bits, STATE_VISIBLE, !node.offscreen);
    set_bit(&mut bits, STATE_DEFUNCT, false);
    if let Some(checked) = node.checked {
        set_bit(&mut bits, STATE_CHECKABLE, true);
        set_bit(&mut bits, STATE_CHECKED, checked);
    }
    if let Some(selected) = node.selected {
        set_bit(&mut bits, STATE_SELECTABLE, true);
        set_bit(&mut bits, STATE_SELECTED, selected);
    }
    if let Some(expanded) = node.expanded {
        set_bit(&mut bits, STATE_EXPANDABLE, true);
        set_bit(&mut bits, STATE_EXPANDED, expanded);
        set_bit(&mut bits, STATE_COLLAPSED, !expanded);
    }
    let editable = matches!(
        node.role,
        A11yRole::TextField | A11yRole::NumberField
    ) && !node.read_only;
    set_bit(&mut bits, STATE_EDITABLE, editable);
    set_bit(&mut bits, STATE_READ_ONLY, node.read_only);
    vec![bits as u32, (bits >> 32) as u32]
}

fn actions_of(node: &A11yNode) -> bool {
    matches!(
        node.role,
        A11yRole::Button
            | A11yRole::Toggle
            | A11yRole::MenuItem
            | A11yRole::RadioItem
            | A11yRole::TabItem
            | A11yRole::ListItem
            | A11yRole::TreeItem
            | A11yRole::GridCell
            | A11yRole::ComboBox
    )
}

fn primary_action(node: &A11yNode) -> A11yActionKind {
    if node.checked.is_some() {
        A11yActionKind::Toggle
    } else if node.selected.is_some() {
        A11yActionKind::Select
    } else {
        A11yActionKind::Invoke
    }
}

fn interfaces_of(node: &A11yNode, root: bool) -> Vec<String> {
    let mut interfaces = vec![ACCESSIBLE.to_string(), COMPONENT.to_string()];
    if root {
        interfaces.push(APPLICATION.to_string());
    }
    if !root && actions_of(node) {
        interfaces.push(ACTION.to_string());
    }
    if !root && node.range.is_some() {
        interfaces.push(VALUE.to_string());
    }
    interfaces
}

/// Screen-space extents in pixels for a node rectangle in DIPs.
fn extents_dip(tree: &Tree, rect: crate::Rect, coord_type: u32) -> (i32, i32, i32, i32) {
    let scale = tree.scale;
    let (ox, oy) = if coord_type == 0 {
        tree.origin
    } else {
        (0.0, 0.0)
    };
    let x = (ox + rect.left as f64 * scale).round() as i32;
    let y = (oy + rect.top as f64 * scale).round() as i32;
    let w = (rect.width() as f64 * scale).round() as i32;
    let h = (rect.height() as f64 * scale).round() as i32;
    (x, y, w.max(0), h.max(0))
}

struct Tree {
    nodes: Vec<A11yNode>,
    generation: u64,
    title: String,
    app_name: String,
    scale: f64,
    /// Client-area origin in root pixels.
    origin: (f64, f64),
    /// Client size in DIPs.
    size: (f64, f64),
}

struct Shared {
    tree: Mutex<Tree>,
    applications: Mutex<i32>,
    bus: Mutex<String>,
    desktop: Mutex<(String, OwnedObjectPath)>,
    actions: Mutex<VecDeque<A11yAction>>,
    wake: UnixStream,
}

fn empty_ref() -> (String, OwnedObjectPath) {
    (
        String::new(),
        OwnedObjectPath::try_from("/").expect("root path"),
    )
}

impl Shared {
    fn bus_name(&self) -> String {
        self.bus.lock().map(|bus| bus.clone()).unwrap_or_default()
    }

    fn node<R>(&self, generation: u64, index: usize, f: impl FnOnce(&Tree, &A11yNode) -> R) -> Option<R> {
        let tree = self.tree.lock().ok()?;
        if tree.generation != generation {
            return None;
        }
        let node = tree.nodes.get(index)?;
        Some(f(&tree, node))
    }

    fn references(&self, tree: &Tree, indices: &[usize]) -> Vec<(String, OwnedObjectPath)> {
        let bus = self.bus_name();
        indices
            .iter()
            .filter_map(|index| {
                let path = format!("/org/a11y/atspi/accessible/{}/{}", tree.generation, index);
                OwnedObjectPath::try_from(path).ok().map(|path| (bus.clone(), path))
            })
            .collect()
    }

    fn root_reference(&self) -> (String, OwnedObjectPath) {
        let bus = self.bus_name();
        (
            bus,
            OwnedObjectPath::try_from(ROOT_PATH).expect("root path"),
        )
    }

    fn push(&self, action: A11yAction) {
        if let Ok(mut actions) = self.actions.lock() {
            actions.push_back(action);
        }
        let mut wake = &self.wake;
        let _ = wake.write(&[1u8]);
    }
}

/// The accessibility bus connection and the served objects.
pub(crate) struct A11yBus {
    connection: Option<Connection>,
    shared: Arc<Shared>,
    generation: u64,
    served: Vec<String>,
}

impl A11yBus {
    /// Connect to the accessibility bus and register the root object. When no
    /// accessibility bus is available (no `AT_SPI_BUS_ADDRESS` and no
    /// `org.a11y.Bus` on the session bus) every call is a no-op.
    pub(crate) fn start(wake: UnixStream, app_name: String, title: String) -> Self {
        let shared = Arc::new(Shared {
            tree: Mutex::new(Tree {
                nodes: Vec::new(),
                generation: 0,
                title,
                app_name,
                scale: 1.0,
                origin: (0.0, 0.0),
                size: (0.0, 0.0),
            }),
            applications: Mutex::new(0),
            bus: Mutex::new(String::new()),
            desktop: Mutex::new(empty_ref()),
            actions: Mutex::new(VecDeque::new()),
            wake,
        });
        let mut bus = Self {
            connection: None,
            shared: shared.clone(),
            generation: 0,
            served: Vec::new(),
        };
        let Some(connection) = connect_bus() else {
            return bus;
        };
        let name = connection
            .unique_name()
            .map(|name| name.to_string())
            .unwrap_or_default();
        if let Ok(mut slot) = shared.bus.lock() {
            *slot = name.clone();
        }
        let root = OwnedObjectPath::try_from(ROOT_PATH).expect("root path");
        let registered = connection
            .object_server()
            .at(ROOT_PATH, ApplicationInterface { shared: shared.clone() })
            .is_ok()
            && connection
                .object_server()
                .at(ROOT_PATH, RootAccessible { shared: shared.clone() })
                .is_ok()
            && connection
                .object_server()
                .at(ROOT_PATH, RootComponent { shared: shared.clone() })
                .is_ok();
        if !registered {
            return bus;
        }
        if let Ok(reply) = connection.call_method(
            Some(REGISTRY),
            ROOT_PATH,
            Some("org.a11y.atspi.Socket"),
            "Embed",
            &((name.as_str(), root),),
        ) {
            if let Ok((service, path)) = reply.body().deserialize::<(String, OwnedObjectPath)>() {
                if let Ok(mut desktop) = shared.desktop.lock() {
                    *desktop = (service, path);
                }
            }
        }
        bus.connection = Some(connection);
        bus
    }

    pub(crate) fn active(&self) -> bool {
        self.connection.is_some()
    }

    pub(crate) fn drain(&self) -> Vec<A11yAction> {
        self.shared
            .actions
            .lock()
            .map(|mut actions| actions.drain(..).collect())
            .unwrap_or_default()
    }

    /// Replace the served tree with a fresh snapshot and re-register the node
    /// objects under a new generation.
    pub(crate) fn refresh(
        &mut self,
        nodes: Vec<A11yNode>,
        scale: f64,
        origin: (f64, f64),
        size: (f64, f64),
        title: String,
    ) {
        self.generation = self.generation.wrapping_add(1).max(1);
        let generation = self.generation;
        if let Ok(mut tree) = self.shared.tree.lock() {
            tree.nodes = nodes;
            tree.generation = generation;
            tree.scale = scale.max(0.01);
            tree.origin = origin;
            tree.size = size;
            tree.title = title;
        }
        let Some(connection) = self.connection.as_ref() else {
            return;
        };
        for path in self.served.drain(..) {
            let _ = connection
                .object_server()
                .remove::<NodeAccessible, _>(path.as_str());
            let _ = connection
                .object_server()
                .remove::<NodeComponent, _>(path.as_str());
            let _ = connection
                .object_server()
                .remove::<NodeAction, _>(path.as_str());
            let _ = connection
                .object_server()
                .remove::<NodeValue, _>(path.as_str());
        }
        let count = self
            .shared
            .tree
            .lock()
            .map(|tree| tree.nodes.len())
            .unwrap_or(0);
        for index in 0..count {
            let path = format!("/org/a11y/atspi/accessible/{generation}/{index}");
            let accessible = NodeAccessible {
                shared: self.shared.clone(),
                generation,
                index,
            };
            let component = NodeComponent {
                shared: self.shared.clone(),
                generation,
                index,
            };
            let action = NodeAction {
                shared: self.shared.clone(),
                generation,
                index,
            };
            let value = NodeValue {
                shared: self.shared.clone(),
                generation,
                index,
            };
            let ok = connection.object_server().at(path.as_str(), accessible).is_ok()
                && connection.object_server().at(path.as_str(), component).is_ok()
                && connection.object_server().at(path.as_str(), action).is_ok()
                && connection.object_server().at(path.as_str(), value).is_ok();
            if ok {
                self.served.push(path);
            }
        }
    }
}

fn connect_bus() -> Option<Connection> {
    let from_env = std::env::var("AT_SPI_BUS_ADDRESS")
        .ok()
        .filter(|address| !address.is_empty());
    let address = match from_env {
        Some(address) => address,
        None => {
            let session = Connection::session().ok()?;
            let reply = session
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.a11y.Bus"),
                    "GetAddress",
                    &(),
                )
                .ok()?;
            reply.body().deserialize::<String>().ok()?
        }
    };
    zbus::blocking::connection::Builder::address(address.as_str())
        .ok()?
        .build()
        .ok()
}

/// `org.a11y.atspi.Application` on the root object.
struct ApplicationInterface {
    shared: Arc<Shared>,
}

#[interface(name = "org.a11y.atspi.Application")]
impl ApplicationInterface {
    #[zbus(property)]
    fn toolkit_name(&self) -> String {
        TOOLKIT.to_string()
    }

    #[zbus(property)]
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    #[zbus(property)]
    fn atspi_version(&self) -> String {
        ATSPI_VERSION.to_string()
    }

    #[zbus(property)]
    fn id(&self) -> i32 {
        self.shared.applications.lock().map(|id| *id).unwrap_or(0)
    }

    #[zbus(property)]
    fn set_id(&self, id: i32) {
        if let Ok(mut slot) = self.shared.applications.lock() {
            *slot = id;
        }
    }
}

/// `org.a11y.atspi.Accessible` on the application root.
struct RootAccessible {
    shared: Arc<Shared>,
}

#[interface(name = "org.a11y.atspi.Accessible")]
impl RootAccessible {
    #[zbus(property)]
    fn name(&self) -> String {
        self.shared
            .tree
            .lock()
            .map(|tree| tree.title.clone())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn description(&self) -> String {
        self.shared
            .tree
            .lock()
            .map(|tree| tree.app_name.clone())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn parent(&self) -> (String, OwnedObjectPath) {
        self.shared
            .desktop
            .lock()
            .map(|desktop| desktop.clone())
            .unwrap_or_else(|_| empty_ref())
    }

    #[zbus(property)]
    fn child_count(&self) -> i32 {
        self.shared
            .tree
            .lock()
            .map(|tree| tree.nodes.iter().filter(|node| node.parent.is_none()).count() as i32)
            .unwrap_or(0)
    }

    #[zbus(property)]
    fn locale(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn accessible_id(&self) -> String {
        "bamboo-root".to_string()
    }

    fn get_role(&self) -> u32 {
        75
    }

    fn get_role_name(&self) -> String {
        "application".to_string()
    }

    fn get_localized_role_name(&self) -> String {
        "application".to_string()
    }

    fn get_state(&self) -> Vec<u32> {
        let mut bits = 0u64;
        set_bit(&mut bits, STATE_SHOWING, true);
        set_bit(&mut bits, STATE_VISIBLE, true);
        set_bit(&mut bits, STATE_ENABLED, true);
        set_bit(&mut bits, STATE_SENSITIVE, true);
        vec![bits as u32, (bits >> 32) as u32]
    }

    fn get_interfaces(&self) -> Vec<String> {
        vec![
            ACCESSIBLE.to_string(),
            COMPONENT.to_string(),
            APPLICATION.to_string(),
        ]
    }

    fn get_attributes(&self) -> HashMap<String, String> {
        HashMap::new()
    }

    fn get_application(&self) -> ((String, OwnedObjectPath),) {
        (self.shared.root_reference(),)
    }

    fn get_relation_set(&self) -> Vec<(u32, Vec<(String, OwnedObjectPath)>)> {
        Vec::new()
    }

    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        let Ok(tree) = self.shared.tree.lock() else {
            return Vec::new();
        };
        let indices: Vec<usize> = tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.parent.is_none())
            .map(|(index, _)| index)
            .collect();
        self.shared.references(&tree, &indices)
    }

    fn get_child_at_index(&self, index: i32) -> ((String, OwnedObjectPath),) {
        let Ok(tree) = self.shared.tree.lock() else {
            return (empty_ref(),);
        };
        let roots: Vec<usize> = tree
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.parent.is_none())
            .map(|(index, _)| index)
            .collect();
        match usize::try_from(index).ok().and_then(|index| roots.get(index)) {
            Some(index) => (
                self.shared
                    .references(&tree, &[*index])
                    .into_iter()
                    .next()
                    .unwrap_or_else(empty_ref),
            ),
            None => (empty_ref(),),
        }
    }

    fn get_index_in_parent(&self) -> i32 {
        -1
    }
}

/// `org.a11y.atspi.Component` on the application root (the client area).
struct RootComponent {
    shared: Arc<Shared>,
}

#[interface(name = "org.a11y.atspi.Component")]
impl RootComponent {
    fn contains(&self, x: i32, y: i32, coord_type: u32) -> bool {
        let Ok(tree) = self.shared.tree.lock() else {
            return false;
        };
        let (x0, y0, w, h) = root_extents(&tree, coord_type);
        x >= x0 && y >= y0 && x < x0 + w && y < y0 + h
    }

    fn get_accessible_at_point(
        &self,
        _x: i32,
        _y: i32,
        _coord_type: u32,
    ) -> ((String, OwnedObjectPath),) {
        (self.shared.root_reference(),)
    }

    fn get_extents(&self, coord_type: u32) -> ((i32, i32, i32, i32),) {
        let extents = self
            .shared
            .tree
            .lock()
            .map(|tree| root_extents(&tree, coord_type))
            .unwrap_or((0, 0, 0, 0));
        (extents,)
    }

    fn get_layer(&self) -> u32 {
        0
    }

    fn grab_focus(&self) -> bool {
        false
    }

    fn scroll_to(&self, _scroll_type: u32) -> bool {
        false
    }

    fn scroll_to_point(&self, _coord_type: u32, _x: i32, _y: i32) -> bool {
        false
    }
}

fn root_extents(tree: &Tree, coord_type: u32) -> (i32, i32, i32, i32) {
    let (ox, oy) = if coord_type == 0 {
        tree.origin
    } else {
        (0.0, 0.0)
    };
    (
        ox.round() as i32,
        oy.round() as i32,
        (tree.size.0 * tree.scale).round() as i32,
        (tree.size.1 * tree.scale).round() as i32,
    )
}

/// `org.a11y.atspi.Accessible` on one node.
struct NodeAccessible {
    shared: Arc<Shared>,
    generation: u64,
    index: usize,
}

impl NodeAccessible {
    fn display_name(&self) -> String {
        self.shared
            .node(self.generation, self.index, |_, node| node.name.clone())
            .unwrap_or_default()
    }

    fn description_text(&self) -> String {
        self.shared
            .node(self.generation, self.index, |_, node| {
                node.description.clone().unwrap_or_default()
            })
            .unwrap_or_default()
    }

    fn children(&self) -> Vec<usize> {
        self.shared
            .node(self.generation, self.index, |_, node| node.children.clone())
            .unwrap_or_default()
    }

    fn parent_ref(&self) -> (String, OwnedObjectPath) {
        self.shared
            .node(self.generation, self.index, |tree, node| {
                node.parent
                    .map(|parent| {
                        let path = format!(
                            "/org/a11y/atspi/accessible/{}/{}",
                            tree.generation, parent
                        );
                        let bus = self.shared.bus_name();
                        OwnedObjectPath::try_from(path)
                            .map(|path| (bus, path))
                            .unwrap_or_else(|_| empty_ref())
                    })
                    .unwrap_or_else(|| self.shared.root_reference())
            })
            .unwrap_or_else(empty_ref)
    }
}

#[interface(name = "org.a11y.atspi.Accessible")]
impl NodeAccessible {
    #[zbus(property)]
    fn name(&self) -> String {
        self.display_name()
    }

    #[zbus(property)]
    fn description(&self) -> String {
        self.description_text()
    }

    #[zbus(property)]
    fn parent(&self) -> (String, OwnedObjectPath) {
        self.parent_ref()
    }

    #[zbus(property)]
    fn child_count(&self) -> i32 {
        self.children().len() as i32
    }

    #[zbus(property)]
    fn locale(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn accessible_id(&self) -> String {
        self.shared
            .node(self.generation, self.index, |_, node| {
                node.automation_id
                    .clone()
                    .unwrap_or_else(|| node.id.0.to_string())
            })
            .unwrap_or_default()
    }

    fn get_role(&self) -> u32 {
        self.shared
            .node(self.generation, self.index, |_, node| role_of(node.role).0)
            .unwrap_or(0)
    }

    fn get_role_name(&self) -> String {
        self.shared
            .node(self.generation, self.index, |_, node| role_of(node.role).1.to_string())
            .unwrap_or_default()
    }

    fn get_localized_role_name(&self) -> String {
        self.get_role_name()
    }

    fn get_state(&self) -> Vec<u32> {
        self.shared
            .node(self.generation, self.index, |_, node| state_of(node))
            .unwrap_or_else(|| vec![0, 0])
    }

    fn get_interfaces(&self) -> Vec<String> {
        self.shared
            .node(self.generation, self.index, |_, node| interfaces_of(node, false))
            .unwrap_or_else(|| vec![ACCESSIBLE.to_string()])
    }

    fn get_attributes(&self) -> HashMap<String, String> {
        HashMap::new()
    }

    fn get_application(&self) -> ((String, OwnedObjectPath),) {
        (self.shared.root_reference(),)
    }

    fn get_relation_set(&self) -> Vec<(u32, Vec<(String, OwnedObjectPath)>)> {
        Vec::new()
    }

    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        let Ok(tree) = self.shared.tree.lock() else {
            return Vec::new();
        };
        if tree.generation != self.generation {
            return Vec::new();
        }
        let Some(node) = tree.nodes.get(self.index) else {
            return Vec::new();
        };
        self.shared.references(&tree, &node.children)
    }

    fn get_child_at_index(&self, index: i32) -> ((String, OwnedObjectPath),) {
        let children = self.children();
        match usize::try_from(index)
            .ok()
            .and_then(|index| children.get(index))
        {
            Some(child) => {
                let Ok(tree) = self.shared.tree.lock() else {
                    return (empty_ref(),);
                };
                (
                    self.shared
                        .references(&tree, &[*child])
                        .into_iter()
                        .next()
                        .unwrap_or_else(empty_ref),
                )
            }
            None => (empty_ref(),),
        }
    }

    fn get_index_in_parent(&self) -> i32 {
        self.shared
            .node(self.generation, self.index, |tree, node| {
                let siblings = match node.parent {
                    Some(parent) => tree
                        .nodes
                        .get(parent)
                        .map(|parent| parent.children.clone())
                        .unwrap_or_default(),
                    None => tree
                        .nodes
                        .iter()
                        .enumerate()
                        .filter(|(_, node)| node.parent.is_none())
                        .map(|(index, _)| index)
                        .collect(),
                };
                siblings
                    .iter()
                    .position(|index| *index == self.index)
                    .map(|position| position as i32)
                    .unwrap_or(-1)
            })
            .unwrap_or(-1)
    }
}

/// `org.a11y.atspi.Component` on one node.
struct NodeComponent {
    shared: Arc<Shared>,
    generation: u64,
    index: usize,
}

impl NodeComponent {
    fn extents(&self, coord_type: u32) -> (i32, i32, i32, i32) {
        self.shared
            .node(self.generation, self.index, |tree, node| {
                extents_dip(tree, node.rect, coord_type)
            })
            .unwrap_or((0, 0, 0, 0))
    }
}

#[interface(name = "org.a11y.atspi.Component")]
impl NodeComponent {
    fn contains(&self, x: i32, y: i32, coord_type: u32) -> bool {
        let (x0, y0, w, h) = self.extents(coord_type);
        x >= x0 && y >= y0 && x < x0 + w && y < y0 + h
    }

    fn get_accessible_at_point(
        &self,
        _x: i32,
        _y: i32,
        _coord_type: u32,
    ) -> ((String, OwnedObjectPath),) {
        let Ok(tree) = self.shared.tree.lock() else {
            return (empty_ref(),);
        };
        if tree.generation != self.generation {
            return (empty_ref(),);
        }
        (
            self.shared
                .references(&tree, &[self.index])
                .into_iter()
                .next()
                .unwrap_or_else(empty_ref),
        )
    }

    fn get_extents(&self, coord_type: u32) -> ((i32, i32, i32, i32),) {
        (self.extents(coord_type),)
    }

    fn get_layer(&self) -> u32 {
        0
    }

    fn grab_focus(&self) -> bool {
        let action = self.shared.node(self.generation, self.index, |_, node| A11yAction {
            kind: A11yActionKind::Focus,
            id: node.id,
            child: node.child,
            value: None,
            number: None,
        });
        match action {
            Some(action) => {
                self.shared.push(action);
                true
            }
            None => false,
        }
    }

    fn scroll_to(&self, _scroll_type: u32) -> bool {
        false
    }

    fn scroll_to_point(&self, _coord_type: u32, _x: i32, _y: i32) -> bool {
        false
    }
}

/// `org.a11y.atspi.Action` on one node.
struct NodeAction {
    shared: Arc<Shared>,
    generation: u64,
    index: usize,
}

impl NodeAction {
    fn actionable(&self) -> bool {
        self.shared
            .node(self.generation, self.index, |_, node| actions_of(node))
            .unwrap_or(false)
    }
}

#[interface(name = "org.a11y.atspi.Action")]
impl NodeAction {
    #[zbus(property, name = "NActions")]
    fn n_actions(&self) -> i32 {
        i32::from(self.actionable())
    }

    fn get_name(&self, _index: i32) -> String {
        "click".to_string()
    }

    fn get_localized_name(&self, _index: i32) -> String {
        "click".to_string()
    }

    fn get_description(&self, _index: i32) -> String {
        String::new()
    }

    fn get_key_binding(&self, _index: i32) -> String {
        String::new()
    }

    fn get_actions(&self) -> Vec<(String, String, String)> {
        if self.actionable() {
            vec![(
                "click".to_string(),
                String::new(),
                String::new(),
            )]
        } else {
            Vec::new()
        }
    }

    fn do_action(&self, index: i32) -> bool {
        if index != 0 || !self.actionable() {
            return false;
        }
        let action = self.shared.node(self.generation, self.index, |_, node| A11yAction {
            kind: primary_action(node),
            id: node.id,
            child: node.child,
            value: None,
            number: None,
        });
        match action {
            Some(action) => {
                self.shared.push(action);
                true
            }
            None => false,
        }
    }
}

/// `org.a11y.atspi.Value` on one node with a range.
struct NodeValue {
    shared: Arc<Shared>,
    generation: u64,
    index: usize,
}

impl NodeValue {
    fn range(&self) -> Option<(f64, f64, f64)> {
        self.shared
            .node(self.generation, self.index, |_, node| node.range)
            .flatten()
    }
}

#[interface(name = "org.a11y.atspi.Value")]
impl NodeValue {
    #[zbus(property)]
    fn current_value(&self) -> f64 {
        self.range().map(|range| range.2).unwrap_or(0.0)
    }

    #[zbus(property)]
    fn set_current_value(&self, value: f64) {
        let action = self.shared.node(self.generation, self.index, |_, node| {
            let range = node.range.map(|range| {
                let (min, max) = (range.0, range.1);
                value.clamp(min, max)
            });
            A11yAction {
                kind: A11yActionKind::SetValue,
                id: node.id,
                child: node.child,
                value: Some(value.to_string()),
                number: range,
            }
        });
        if let Some(action) = action {
            self.shared.push(action);
        }
    }

    #[zbus(property)]
    fn maximum_value(&self) -> f64 {
        self.range().map(|range| range.1).unwrap_or(0.0)
    }

    #[zbus(property)]
    fn minimum_value(&self) -> f64 {
        self.range().map(|range| range.0).unwrap_or(0.0)
    }

    #[zbus(property)]
    fn minimum_increment(&self) -> f64 {
        let Some((min, max, _)) = self.range() else {
            return 0.0;
        };
        ((max - min) / 100.0).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_and_states_follow_the_atspi_numbers() {
        assert_eq!(role_of(A11yRole::Button), (43, "push button"));
        assert_eq!(role_of(A11yRole::Heading), (83, "heading"));
        assert_eq!(role_of(A11yRole::TreeItem), (91, "tree item"));
        let mut node = crate::a11y::A11yNode {
            id: crate::WidgetId::new("node"),
            role: A11yRole::Button,
            child: None,
            name: "Ok".into(),
            automation_id: None,
            description: None,
            value: None,
            enabled: true,
            focusable: true,
            focused: true,
            checked: Some(true),
            selected: Some(false),
            range: None,
            read_only: false,
            text_selection: None,
            rect: crate::Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            offscreen: false,
            expanded: None,
            scroll: None,
            grid_row: None,
            grid_column: None,
            grid: None,
            parent: None,
            children: Vec::new(),
        };
        let state = state_of(&node);
        let bits = (state[1] as u64) << 32 | state[0] as u64;
        for bit in [STATE_FOCUSED, STATE_FOCUSABLE, STATE_ENABLED, STATE_CHECKED] {
            assert_ne!(bits & (1 << bit), 0, "bit {bit} missing");
        }
        assert_eq!(bits & (1 << STATE_SELECTED), 0);
        node.checked = None;
        node.selected = Some(true);
        assert_eq!(primary_action(&node), A11yActionKind::Select);
    }

    #[test]
    fn extents_scale_and_offset_the_dip_rect() {
        let tree = Tree {
            nodes: Vec::new(),
            generation: 1,
            title: "t".into(),
            app_name: "a".into(),
            scale: 2.0,
            origin: (100.0, 50.0),
            size: (100.0, 50.0),
        };
        let rect = crate::Rect::from_xywh(10.0, 20.0, 30.0, 40.0);
        assert_eq!(extents_dip(&tree, rect, 0), (120, 90, 60, 80));
        assert_eq!(extents_dip(&tree, rect, 1), (20, 40, 60, 80));
        assert_eq!(root_extents(&tree, 0), (100, 50, 200, 100));
    }

    fn sample_nodes() -> Vec<A11yNode> {
        let base = crate::a11y::A11yNode {
            id: crate::WidgetId::new("button"),
            role: A11yRole::Button,
            child: None,
            name: "播放".into(),
            automation_id: None,
            description: None,
            value: None,
            enabled: true,
            focusable: true,
            focused: false,
            checked: None,
            selected: None,
            range: None,
            read_only: false,
            text_selection: None,
            rect: crate::Rect::from_xywh(10.0, 10.0, 60.0, 20.0),
            offscreen: false,
            expanded: None,
            scroll: None,
            grid_row: None,
            grid_column: None,
            grid: None,
            parent: None,
            children: Vec::new(),
        };
        let mut slider = base.clone();
        slider.id = crate::WidgetId::new("volume");
        slider.role = A11yRole::Slider;
        slider.name = "音量".into();
        slider.range = Some((0.0, 100.0, 40.0));
        slider.rect = crate::Rect::from_xywh(10.0, 40.0, 60.0, 20.0);
        vec![base, slider]
    }

    /// Register against a mock registry on the session bus (the test points
    /// `AT_SPI_BUS_ADDRESS` at it), then query the served tree like a client.
    #[test]
    fn serves_the_tree_and_queues_actions() {
        use zbus::zvariant::OwnedValue;

        #[derive(Clone, Default)]
        struct MockRegistry {
            plugs: Arc<Mutex<Vec<String>>>,
        }

        #[interface(name = "org.a11y.atspi.Socket")]
        impl MockRegistry {
            #[zbus(name = "Embed")]
            fn embed(&self, plug: (String, OwnedObjectPath)) -> (String, OwnedObjectPath) {
                self.plugs.lock().unwrap().push(plug.0.clone());
                (plug.0, plug.1)
            }
        }

        let Ok(session) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else {
            return;
        };
        let registry = MockRegistry::default();
        let plugs = registry.plugs.clone();
        let server = zbus::blocking::connection::Builder::session()
            .and_then(|builder| builder.name(REGISTRY))
            .and_then(|builder| builder.serve_at(ROOT_PATH, registry))
            .and_then(|builder| builder.build());
        let Ok(_server) = server else {
            // A real registry owns the name: skip instead of failing.
            return;
        };
        // SAFETY: the module's D-Bus tests run in parallel; the variable is
        // only read by A11yBus::start, and this test is the only reader.
        unsafe {
            std::env::set_var("AT_SPI_BUS_ADDRESS", &session);
        }
        let (read, wake) = UnixStream::pair().expect("pipe");
        read.set_nonblocking(true).expect("nonblocking");
        wake.set_nonblocking(true).expect("nonblocking");
        let mut bus = A11yBus::start(wake, "App".into(), "Bamboo".into());
        assert!(bus.active());
        assert_eq!(plugs.lock().unwrap().len(), 1);
        bus.refresh(sample_nodes(), 2.0, (100.0, 50.0), (100.0, 50.0), "Bamboo".into());

        let name = bus.shared.bus_name();
        let client = zbus::blocking::Connection::session().expect("client");
        let root = "/org/a11y/atspi/accessible/root";
        let children = client
            .call_method(
                Some(name.as_str()),
                root,
                Some(ACCESSIBLE),
                "GetChildren",
                &(),
            )
            .expect("children");
        let children: Vec<(String, OwnedObjectPath)> =
            children.body().deserialize().expect("children body");
        assert_eq!(children.len(), 2);
        let (_, second) = &children[1];
        assert_eq!(second.as_str(), "/org/a11y/atspi/accessible/1/1");
        let role = client
            .call_method(Some(name.as_str()), second.as_str(), Some(ACCESSIBLE), "GetRole", &())
            .expect("role");
        assert_eq!(role.body().deserialize::<u32>().unwrap(), 51);
        let extents = client
            .call_method(
                Some(name.as_str()),
                second.as_str(),
                Some(COMPONENT),
                "GetExtents",
                &(0u32,),
            )
            .expect("extents");
        let (rect,): ((i32, i32, i32, i32),) = extents.body().deserialize().unwrap();
        assert_eq!(rect, (120, 130, 120, 40));
        let value = client
            .call_method(
                Some(name.as_str()),
                second.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(VALUE, "CurrentValue"),
            )
            .expect("value");
        let value: OwnedValue = value.body().deserialize().unwrap();
        let value: f64 = value.downcast_ref::<f64>().unwrap();
        assert_eq!(value, 40.0);
        // DoAction on the button queues an Invoke for the UI thread.
        client
            .call_method(
                Some(name.as_str()),
                children[0].1.as_str(),
                Some(ACTION),
                "DoAction",
                &(0i32,),
            )
            .expect("do action");
        let actions = bus.drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].kind, A11yActionKind::Invoke);
        assert_eq!(actions[0].id, crate::WidgetId::new("button"));
    }
}
