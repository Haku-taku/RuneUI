//! System light/dark preference on Wayland, read from the XDG desktop portal.
//!
//! The portal carries three answers to the same question, and they do not age alike.
//! `org.gnome.desktop.interface color-scheme` is the user's stated preference in the settings
//! store most theming tools write. `org.kde.kdeglobals.Colors:Window` is the KDE scheme's window
//! colour, read live from its file. `org.freedesktop.appearance color-scheme` is the
//! cross-desktop key, but a KDE portal computes it from its own process palette: on a session
//! with no palette manager it keeps the value it read at login. The stores come first and the
//! appearance key is the fallback. A background thread polls over D-Bus — a session bus
//! connection, not a command, so the answer costs no process and no text to parse.

use std::thread;
use std::time::Duration;

use ui_platform::theme::{ThemeHandle, ThemePreference, ThemeWatcher};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

/// How often the background thread re-reads the portal.
const POLL: Duration = Duration::from_millis(1000);

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS_IFACE: &str = "org.freedesktop.portal.Settings";

/// The GNOME/GTK preference, written by most theme tools.
const DESKTOP_PREFERENCE: (&str, &str) = ("org.gnome.desktop.interface", "color-scheme");
/// The KDE scheme's window background, as `R,G,B`.
const KDE_WINDOW: (&str, &str) = ("org.kde.kdeglobals.Colors:Window", "BackgroundNormal");
/// The cross-desktop key: 0 no preference, 1 prefer dark, 2 prefer light.
const APPEARANCE: (&str, &str) = ("org.freedesktop.appearance", "color-scheme");

/// The portal backend's own threshold: it calls a window colour below this grey dark.
const DARK_BELOW: u32 = 192;

/// A watcher backed by the XDG portal's `color-scheme`.
pub struct PortalThemeWatcher {
    shared: ThemeHandle,
    last: ThemePreference,
}

impl PortalThemeWatcher {
    /// Read the current value and start a background thread that follows changes.
    pub fn new() -> Self {
        let proxy = open_settings();
        let initial = proxy
            .as_ref()
            .and_then(read_scheme)
            .unwrap_or(ThemePreference::NoPreference);
        let shared = ThemeHandle::new(initial);
        let sink = shared.clone();
        let _ = thread::Builder::new()
            .name("xdg-appearance".into())
            .spawn(move || watch_loop(proxy, sink));
        Self {
            shared,
            last: initial,
        }
    }
}

impl Default for PortalThemeWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemeWatcher for PortalThemeWatcher {
    fn preference(&self) -> ThemePreference {
        self.shared.get()
    }

    fn poll(&mut self) -> Option<ThemePreference> {
        let now = self.preference();
        if now != self.last {
            self.last = now;
            Some(now)
        } else {
            None
        }
    }

    fn handle(&self) -> ThemeHandle {
        self.shared.clone()
    }
}

/// The portal's settings object, or `None` on a machine with no session bus.
fn open_settings() -> Option<Proxy<'static>> {
    let connection = Connection::session().ok()?;
    Proxy::new(&connection, PORTAL_DEST, PORTAL_PATH, SETTINGS_IFACE).ok()
}

/// The scheme the session states, from the first source that answers.
fn read_scheme(proxy: &Proxy<'static>) -> Option<ThemePreference> {
    read_desktop_preference(proxy)
        .or_else(|| read_kde_window(proxy))
        .or_else(|| read_appearance(proxy))
}

fn read_one(proxy: &Proxy<'static>, key: (&str, &str)) -> Option<OwnedValue> {
    proxy.call("ReadOne", &key).ok()
}

/// `prefer-dark` or `prefer-light`; the store's own `default` is not an answer.
fn read_desktop_preference(proxy: &Proxy<'static>) -> Option<ThemePreference> {
    let value = read_one(proxy, DESKTOP_PREFERENCE)?;
    match text(&value)? {
        "prefer-dark" => Some(ThemePreference::PreferDark),
        "prefer-light" => Some(ThemePreference::PreferLight),
        _ => None,
    }
}

/// The KDE scheme's window colour, judged by the grey the portal backend itself uses.
fn read_kde_window(proxy: &Proxy<'static>) -> Option<ThemePreference> {
    let value = read_one(proxy, KDE_WINDOW)?;
    let (red, green, blue) = channels(text(&value)?)?;
    let gray = (red * 11 + green * 16 + blue * 5) / 32;
    Some(if gray < DARK_BELOW {
        ThemePreference::PreferDark
    } else {
        ThemePreference::PreferLight
    })
}

fn read_appearance(proxy: &Proxy<'static>) -> Option<ThemePreference> {
    let value = read_one(proxy, APPEARANCE)?;
    appearance(&value)
}

/// A string answer, unwrapped as far as the backend nested it.
fn text<'a>(value: &'a Value<'_>) -> Option<&'a str> {
    match value {
        Value::Str(text) => Some(text.as_str()),
        Value::Value(inner) => text(inner),
        _ => None,
    }
}

/// `"224,214,225"` as its three channels.
fn channels(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split(',').map(|part| part.trim().parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// The cross-desktop key: 1 prefer dark, 2 prefer light, anything else no answer.
fn appearance(value: &Value<'_>) -> Option<ThemePreference> {
    match value {
        Value::U32(1) => Some(ThemePreference::PreferDark),
        Value::U32(2) => Some(ThemePreference::PreferLight),
        Value::Value(inner) => appearance(inner),
        _ => None,
    }
}

fn watch_loop(proxy: Option<Proxy<'static>>, shared: ThemeHandle) {
    // No portal means nothing to follow; a preference that appears later needs a restart.
    let Some(proxy) = proxy else {
        return;
    };
    loop {
        thread::sleep(POLL);
        let Some(pref) = read_scheme(&proxy) else {
            continue;
        };
        if shared.get() != pref {
            shared.set(pref);
        }
    }
}
