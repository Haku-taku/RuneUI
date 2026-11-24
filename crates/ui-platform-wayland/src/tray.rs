//! The notification area icon on a Linux desktop: a StatusNotifierItem and its D-Bus menu.
//!
//! The panel owns the tray, so the icon is a set of D-Bus objects on the session bus. The
//! watcher tells the panel where they are; the panel reads the picture, the tooltip and the
//! menu from them, and calls their methods when the user clicks. The shape of those objects is
//! the one Qt publishes in `qstatusnotifieritemadaptor_p.h` and `qdbusmenuadaptor_p.h`
//! (Qt 6.12), so KDE and GNOME panels read the same properties and events this module writes.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ui_core::Id;
use ui_core::event::PointerButton;
use ui_core::geom::Point;
use ui_core::menu::MenuItem;
use ui_platform::tray::{Icon, Menu, MenuEntry, TrayEvent, TrayHandle, TrayId};
use zbus::blocking::Connection;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

const WATCHER_BUS: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";

/// The root row of every dbusmenu. Descendants are numbered from one.
const MENU_ROOT: i32 = 0;

/// What the panel sends as the event id when it chooses a row.
const MENU_EVENT_CLICKED: &str = "clicked";

/// The status every item in this process reports: present and not asking for attention.
const STATUS_ACTIVE: &str = "Active";

/// The category a screenshot tool belongs to.
const CATEGORY_APPLICATION: &str = "ApplicationStatus";

/// The revision a dbusmenu starts at. `set_menu` bumps it so a panel holding an old layout
/// asks for a new one.
const FIRST_REVISION: u32 = 1;

/// Two icons in one process need different bus paths and names.
static NEXT_ICON: AtomicU32 = AtomicU32::new(0);

/// An icon's number, for the object path and the `Id` property.
fn icon_number() -> u32 {
    NEXT_ICON.fetch_add(1, Ordering::Relaxed)
}

/// The D-Bus name, objects and state behind one icon.
struct IconState {
    item_path: String,
    menu_path: String,
    bus_name: Option<String>,
    connection: Connection,
    shared: Arc<Shared>,
}

/// The state both D-Bus interfaces read and the handle writes.
struct Shared {
    number: u32,
    id: TrayId,
    icon: std::sync::Mutex<Icon>,
    tooltip: std::sync::Mutex<String>,
    menu: std::sync::Mutex<Option<Menu>>,
    revision: AtomicU32,
    events: TrayQueue,
    waker: Option<Arc<dyn ui_platform::jobs::Waker>>,
}

/// What a panel asked the icon to do. The D-Bus methods run on zbus's executor thread, so
/// the app's loop must be woken before it can drain the queue on its own turn.
pub(crate) type TrayQueue = Arc<std::sync::Mutex<Vec<(TrayId, TrayEvent)>>>;

/// An icon in the notification area.
pub(crate) struct SniTrayIcon {
    state: IconState,
}

impl SniTrayIcon {
    /// Publish the icon on the session bus and register it with the running panel.
    pub(crate) fn create(
        id: TrayId,
        icon: Icon,
        events: TrayQueue,
        waker: Option<Arc<dyn ui_platform::jobs::Waker>>,
    ) -> Result<Self, String> {
        let number = icon_number();
        let item_path = "/StatusNotifierItem".to_string();
        let menu_path = "/StatusNotifierMenu".to_string();
        let connection =
            Connection::session().map_err(|error| format!("D-Bus session: {error}"))?;
        let shared = Arc::new(Shared {
            number,
            id,
            icon: std::sync::Mutex::new(icon),
            tooltip: std::sync::Mutex::new(String::new()),
            menu: std::sync::Mutex::new(None),
            revision: AtomicU32::new(FIRST_REVISION),
            events,
            waker,
        });

        {
            let server = connection.object_server();
            server
                .at(item_path.as_str(), StatusItem::new(Arc::clone(&shared)))
                .map_err(|error| format!("StatusNotifierItem object: {error}"))?;
            server
                .at(menu_path.as_str(), DbusMenu::new(Arc::clone(&shared)))
                .map_err(|error| format!("dbusmenu object: {error}"))?;
        }

        let bus_name = format!("org.crabsnap.TrayIcon{number}");
        connection
            .request_name(bus_name.as_str())
            .map_err(|error| format!("D-Bus name {bus_name}: {error}"))?;
        let mut state = IconState {
            item_path,
            menu_path,
            bus_name: Some(bus_name),
            connection,
            shared,
        };
        // Register after the objects exist: a watcher that looks the name up when it hears
        // the registration finds everything it needs to draw the icon.
        if let Err(error) = register(&state) {
            state.withdraw();
            return Err(error);
        }
        Ok(Self { state })
    }

    fn changed(&self, signal: Changed) {
        let server = self.state.connection.object_server();
        let Ok(item) = server.interface::<_, StatusItem>(self.state.item_path.as_str()) else {
            return;
        };
        let emitter = item.signal_emitter();
        let emitted = match signal {
            Changed::Icon => zbus::block_on(StatusItem::new_icon(emitter)),
            Changed::Tooltip => zbus::block_on(StatusItem::new_tool_tip(emitter)),
            Changed::Menu => zbus::block_on(StatusItem::new_menu(emitter)),
        };
        // The panel may ignore a signal while its menu is open; its next GetLayout or
        // property read still sees the state behind the object.
        let _ = emitted;
    }

    fn layout_changed(&self) {
        let server = self.state.connection.object_server();
        let Ok(menu) = server.interface::<_, DbusMenu>(self.state.menu_path.as_str()) else {
            return;
        };
        let revision = self.state.shared.revision.load(Ordering::Relaxed);
        let _ = zbus::block_on(DbusMenu::layout_updated(
            menu.signal_emitter(),
            revision,
            MENU_ROOT,
        ));
    }
}

enum Changed {
    Icon,
    Tooltip,
    Menu,
}

impl IconState {
    /// Stop being visible by leaving the bus. The objects stay registered so showing the
    /// icon again needs no reconstruction; the wrapper owns the connection until drop.
    fn withdraw(&mut self) {
        let Some(name) = self.bus_name.take() else {
            return;
        };
        let _ = self.connection.release_name(name.as_str());
    }
}

impl Drop for SniTrayIcon {
    fn drop(&mut self) {
        self.state.withdraw();
    }
}

impl TrayHandle for SniTrayIcon {
    fn set_icon(&mut self, picture: Icon) -> Result<(), String> {
        *self
            .state
            .shared
            .icon
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = picture;
        self.changed(Changed::Icon);
        Ok(())
    }

    fn set_tooltip(&mut self, tooltip: &str) {
        *self
            .state
            .shared
            .tooltip
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = tooltip.to_string();
        self.changed(Changed::Tooltip);
    }

    fn set_menu(&mut self, menu: Option<Menu>) {
        *self
            .state
            .shared
            .menu
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = menu;
        self.state.shared.revision.fetch_add(1, Ordering::Relaxed);
        self.changed(Changed::Menu);
        self.layout_changed();
    }

    fn set_visible(&mut self, visible: bool) {
        // SNI has no hidden state: a panel takes the item off the tray when its name leaves
        // the bus. Hiding withdraws the name; showing registers it again. The objects and
        // their state stay, so the picture and menu come back unchanged.
        if visible {
            if self.state.bus_name.is_some() {
                return;
            }
            let name = format!("org.crabsnap.TrayIcon{}", self.state.shared.number);
            if self.state.connection.request_name(name.as_str()).is_ok() {
                self.state.bus_name = Some(name);
                let _ = register(&self.state);
            }
        } else {
            self.state.withdraw();
        }
    }
}

/// Tell the panel there is an item, using the watcher's registration method.
fn register(state: &IconState) -> Result<(), String> {
    let proxy = zbus::blocking::Proxy::new(
        &state.connection,
        WATCHER_BUS,
        WATCHER_PATH,
        WATCHER_INTERFACE,
    )
    .map_err(|error| format!("StatusNotifierWatcher proxy: {error}"))?;
    // The watcher distinguishes a service name from an object path only by the leading
    // slash. Passing a well-known name works on some panels, but the one in this session
    // stores it verbatim and then looks the item up at "/StatusNotifierItem", so the icon
    // never appears. The unique name is what every panel can resolve.
    let unique = state
        .connection
        .unique_name()
        .map(|name| name.as_str().to_owned())
        .unwrap_or_default();
    proxy
        .call::<_, &str, ()>("RegisterStatusNotifierItem", &unique.as_str())
        .map_err(|error| format!("StatusNotifierWatcher registration: {error}"))?;
    Ok(())
}

/// The StatusNotifierItem the panel reads.
struct StatusItem {
    shared: Arc<Shared>,
}

impl StatusItem {
    fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl StatusItem {
    #[zbus(property)]
    fn id(&self) -> String {
        format!("crabsnap-{}", self.shared.number)
    }

    #[zbus(property)]
    fn category(&self) -> String {
        CATEGORY_APPLICATION.to_string()
    }

    #[zbus(property)]
    fn title(&self) -> String {
        // A panel that shows a name beside the icon uses ToolTip's title; the app supplies
        // that string through its Fluent catalog, so this backend inlines no label of its own.
        self.shared
            .tooltip
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        STATUS_ACTIVE.to_string()
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        ObjectPath::from_string_unchecked("/StatusNotifierMenu".to_string()).into()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        let icon = self.shared.icon.lock().unwrap_or_else(|e| e.into_inner());
        vec![pixmap(&icon)]
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    fn tool_tip(&self) -> Tooltip {
        let tooltip = self
            .shared
            .tooltip
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        (String::new(), Vec::new(), tooltip, String::new())
    }

    /// A primary activation: the panel's left-click.
    fn activate(&mut self, x: i32, y: i32) {
        self.report(PointerButton::Primary, x, y);
    }

    /// SNI's secondary activation is a middle-click on KDE; a right-click asks for the menu.
    fn secondary_activate(&mut self, x: i32, y: i32) {
        self.report(PointerButton::Middle, x, y);
    }

    fn context_menu(&mut self, x: i32, y: i32) {
        self.report(PointerButton::Secondary, x, y);
    }

    /// `Scroll` is outside the engine's contract; accepting it keeps the panel from treating
    /// an unsupported method as a broken icon.
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    /// The panel passes an XDG activation token for a click; the engine takes no XDG
    /// activation here, so the method only acknowledges it.
    fn provide_xdg_activation_token(&self, _token: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_menu(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

impl StatusItem {
    fn report(&self, button: PointerButton, x: i32, y: i32) {
        self.shared.report(TrayEvent::Click {
            button,
            at: Point::new(x as f32, y as f32),
        });
    }
}

/// `org.kde.StatusNotifierItem`'s `ToolTip`: icon name, pixmaps, title, description.
type Tooltip = (String, Vec<Pixmap>, String, String);

/// An `IconPixmap` row: width, height, and ARGB32 bytes, top row first.
type Pixmap = (i32, i32, Vec<u8>);

/// `(revision, (id, properties, children))`, as `GetLayout` returns it. The properties are a
/// dictionary (`a{sv}`, not an array of pairs): a panel's parser enters `{sv}`, and an array of
/// `(sv)` structs fails with a message like sd-bus's "Failed to enter a struct".
type Layout = (u32, (i32, Properties, Vec<Value<'static>>));

/// One row's dbusmenu properties.
type Properties = HashMap<String, Value<'static>>;

/// Build a property map from the literal pairs a row spells out.
fn properties<const N: usize>(entries: [(&str, Value<'static>); N]) -> Properties {
    entries
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

/// `com.canonical.dbusmenu` on the menu object.
struct DbusMenu {
    shared: Arc<Shared>,
}

impl DbusMenu {
    fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> String {
        "ltr".to_string()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "normal".to_string()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> Layout {
        let menu = self.shared.menu.lock().unwrap_or_else(|e| e.into_inner());
        let rows = menu.as_ref().map(|menu| build_rows(&menu.entries));
        // A panel may ask for a submenu's children by id; the same tree is walked to find it.
        let level = rows
            .as_ref()
            .and_then(|rows| (parent_id == MENU_ROOT).then_some(rows))
            .or_else(|| {
                rows.as_ref()
                    .and_then(|rows| find_children(rows, parent_id))
            });
        let children = level
            .into_iter()
            .flat_map(|rows| rows.iter().map(layout).collect::<Vec<_>>())
            .collect();
        (
            self.shared.revision.load(Ordering::Relaxed),
            (MENU_ROOT, Properties::new(), children),
        )
    }

    fn event(&mut self, id: i32, event_id: &str, _data: Value<'_>, _timestamp: u32) {
        if event_id != MENU_EVENT_CLICKED {
            return;
        }
        let menu = self.shared.menu.lock().unwrap_or_else(|e| e.into_inner());
        let chosen = menu
            .as_ref()
            .and_then(|menu| find_id(&build_rows(&menu.entries), id));
        drop(menu);
        if let Some(id) = chosen {
            self.shared.report(TrayEvent::Menu { id });
        }
    }

    fn about_to_show(&self, _id: i32) -> bool {
        // The app's menu is already built. Answering true makes the panel read it again with
        // `GetLayout`, which also picks up a `set_menu` since the last opening.
        true
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

impl Shared {
    fn report(&self, event: TrayEvent) {
        let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        events.push((self.id, event));
        drop(events);
        if let Some(waker) = &self.waker {
            waker.wake();
        }
    }
}

/// The ARGB32 bytes a panel expects in `IconPixmap`, top row first.
fn pixmap(icon: &Icon) -> Pixmap {
    let mut data = Vec::with_capacity(icon.rgba.len());
    for pixel in icon.rgba.as_chunks::<4>().0 {
        data.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    (icon.width as i32, icon.height as i32, data)
}

/// A row of the app's menu, numbered as the panel numbers it: one number for the whole tree.
struct Row {
    number: i32,
    app_id: Option<Id>,
    properties: Properties,
    children: Vec<Row>,
}

/// Build one level of rows in menu order. Separators and submenu openers take a number too,
/// so a leaf's number stays the same when rows around it change.
fn build_rows(entries: &[MenuEntry]) -> Vec<Row> {
    let mut next = 1;
    build_level(entries, &mut next)
}

/// Build one level, taking ids from `next` so no two rows in the menu share one.
fn build_level(entries: &[MenuEntry], next: &mut i32) -> Vec<Row> {
    entries
        .iter()
        .map(|entry| {
            let number = *next;
            *next += 1;
            match entry {
                MenuEntry::Separator => Row {
                    number,
                    app_id: None,
                    properties: properties([("type", Value::new("separator".to_string()))]),
                    children: Vec::new(),
                },
                MenuEntry::Item(item) => Row {
                    number,
                    app_id: Some(item.id),
                    properties: row_properties(item, None),
                    children: Vec::new(),
                },
                MenuEntry::Check { item, checked } => Row {
                    number,
                    app_id: Some(item.id),
                    properties: row_properties(item, Some(*checked)),
                    children: Vec::new(),
                },
                MenuEntry::Submenu {
                    label,
                    enabled,
                    entries,
                } => Row {
                    number,
                    // The opener reports nothing; the rows inside it carry the ids.
                    app_id: None,
                    properties: properties([
                        ("label", Value::new(label.clone())),
                        ("enabled", Value::new(*enabled)),
                        ("children-display", Value::new("submenu".to_string())),
                    ]),
                    children: build_level(entries, next),
                },
            }
        })
        .collect()
}

/// The dbusmenu property names, as the spec spells them.
fn row_properties(item: &MenuItem, checked: Option<bool>) -> Properties {
    let mut map = properties([
        ("label", Value::new(item.label.clone())),
        ("enabled", Value::new(item.enabled)),
    ]);
    if let Some(text) = &item.shortcut {
        // dbusmenu takes an array of string arrays; each inner array is one key sequence.
        let shortcut: Vec<Vec<String>> = vec![vec![text.clone()]];
        map.insert("shortcut".to_string(), Value::new(shortcut));
    }
    if let Some(checked) = checked {
        map.insert(
            "toggle-type".to_string(),
            Value::new("checkmark".to_string()),
        );
        map.insert("toggle-state".to_string(), Value::new(i32::from(checked)));
    }
    map
}

/// Flatten one row tree into the layout tuples the panel reads.
fn layout(row: &Row) -> Value<'static> {
    let children: Vec<Value<'static>> = row.children.iter().map(layout).collect();
    Value::new((row.number, row.properties.clone(), children))
}

/// The children of a submenu row, or none if the id names a leaf.
fn find_children(rows: &[Row], target: i32) -> Option<&Vec<Row>> {
    rows.iter()
        .find(|row| row.number == target)
        .map(|row| &row.children)
}

/// The app's id behind the row the panel reports as chosen.
fn find_id(rows: &[Row], target: i32) -> Option<Id> {
    for row in rows {
        if row.number == target {
            return row.app_id;
        }
        if let Some(id) = find_id(&row.children, target) {
            return Some(id);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A panel numbers separators and submenu openers too; a leaf must report its own id
    /// through the same numbering, or the app's handler gets the wrong row.
    #[test]
    fn a_chosen_row_finds_its_id_through_separators_and_submenus() {
        let first = Id::str("first");
        let nested = Id::str("nested");
        let checked = Id::str("checked");
        let menu = Menu::new(vec![
            MenuEntry::item(first, "First"),
            MenuEntry::separator(),
            MenuEntry::submenu("More", vec![MenuEntry::item(nested, "Nested")]),
            MenuEntry::check(checked, "Checked", true),
        ]);
        let rows = build_rows(&menu.entries);
        assert_eq!(find_id(&rows, 1), Some(first));
        assert_eq!(find_id(&rows, 2), None, "a separator has no id");
        assert_eq!(
            find_id(&rows, 4),
            Some(nested),
            "the submenu's child is numbered next"
        );
        assert_eq!(find_id(&rows, 5), Some(checked), "each row takes a number");
    }

    /// A real bus round trip: the objects appear with the spec's properties, and a panel's
    /// activation reaches the queue. Run manually with a private session bus:
    /// `dbus-run-session -- cargo test -p ui-platform-wayland --lib tray::tests::a_panel -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn a_panel_reads_the_icon_and_its_activation_reaches_the_queue() {
        let icon = Icon::from_rgba(vec![255, 0, 0, 128], 1, 1).expect("a one pixel icon");
        let queue: TrayQueue = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut tray = SniTrayIcon::create(TrayId::from_u64(7), icon, Arc::clone(&queue), None)
            .expect("a session bus with a watcher");
        tray.set_tooltip("Crabsnap");
        let connection = Connection::session().expect("a session bus");
        let watcher =
            zbus::blocking::Proxy::new(&connection, WATCHER_BUS, WATCHER_PATH, WATCHER_INTERFACE)
                .expect("a watcher");
        let services: Vec<String> = watcher
            .get_property("RegisteredStatusNotifierItems")
            .expect("the registered items");
        let service = services.first().expect("the icon's registration").clone();
        let proxy = zbus::blocking::Proxy::new(
            &connection,
            service,
            "/StatusNotifierItem",
            "org.kde.StatusNotifierItem",
        )
        .expect("the icon's object");
        let pixmaps: Vec<Pixmap> = proxy.get_property("IconPixmap").expect("an icon pixmap");
        assert_eq!(pixmaps, vec![(1, 1, vec![0, 0, 255, 128])], "ARGB32 bytes");
        let tooltip: Tooltip = proxy.get_property("ToolTip").expect("a tooltip");
        assert_eq!(tooltip.2, "Crabsnap");
        proxy
            .call_method("Activate", &(10i32, 20i32))
            .expect("an activation");
        let events = queue.lock().expect("the queue").clone();
        assert_eq!(events.len(), 1, "one activation: {events:?}");
        assert!(matches!(events[0].1, TrayEvent::Click { .. }));
    }

    /// A row's properties are a dictionary: a panel's parser enters `{sv}` and fails on an
    /// array of `(sv)` structs, which is what a `Vec<(String, Value)>` puts on the wire.
    #[test]
    fn a_layout_row_is_the_signature_a_panel_enters() {
        let menu = Menu::new(vec![MenuEntry::item(Id::str("first"), "First")]);
        let rows = build_rows(&menu.entries);
        assert_eq!(layout(&rows[0]).value_signature().to_string(), "(ia{sv}av)");
    }

    /// The layout a panel reads uses the same numbering as activation events.
    #[test]
    fn the_layout_numbers_children_the_way_events_name_them() {
        let menu = Menu::new(vec![
            MenuEntry::item(Id::str("first"), "First"),
            MenuEntry::submenu("More", vec![MenuEntry::item(Id::str("nested"), "Nested")]),
        ]);
        let rows = build_rows(&menu.entries);
        let values: Vec<i32> = rows.iter().map(|row| row.number).collect();
        assert_eq!(values, vec![1, 2]);
        let nested: Vec<i32> = rows[1].children.iter().map(|row| row.number).collect();
        assert_eq!(nested, vec![3], "submenu children share the one id space");
    }
}
