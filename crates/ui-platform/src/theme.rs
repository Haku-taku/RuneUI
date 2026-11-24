//! Host light/dark preference and the mechanism that keeps it in sync.
//!
//! Portable interface only: a platform crate supplies a concrete watcher (e.g. the XDG
//! portal on Wayland). The host polls it once a turn and forces a frame when it moves;
//! the app reads [`ThemeHandle`], which never needs the watcher.

use std::sync::{Arc, Mutex};

/// The host's stated colour-scheme preference; `NoPreference` means "decide yourself".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePreference {
    /// No stated preference; the app falls back to its own default.
    #[default]
    NoPreference,
    /// The host prefers a dark scheme.
    PreferDark,
    /// The host prefers a light scheme.
    PreferLight,
}

impl ThemePreference {
    /// Whether this preference means dark, given a fallback for `NoPreference`.
    pub fn is_dark(self, fallback_dark: bool) -> bool {
        match self {
            Self::PreferDark => true,
            Self::PreferLight => false,
            Self::NoPreference => fallback_dark,
        }
    }
}

/// A shared read of the current preference.
///
/// A watcher may follow the host on a thread of its own (the portal's does), so the value
/// reaches a frame through this handle rather than through `&mut`: a `view` that cannot
/// poll still reads the scheme in force.
#[derive(Clone, Debug)]
pub struct ThemeHandle(Arc<Mutex<ThemePreference>>);

impl ThemeHandle {
    pub fn new(preference: ThemePreference) -> Self {
        Self(Arc::new(Mutex::new(preference)))
    }

    pub fn get(&self) -> ThemePreference {
        *self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn set(&self, preference: ThemePreference) {
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) = preference;
    }
}

impl Default for ThemeHandle {
    fn default() -> Self {
        Self::new(ThemePreference::NoPreference)
    }
}

/// A source of the host's colour-scheme preference that can report changes.
pub trait ThemeWatcher {
    /// The most recently known preference.
    fn preference(&self) -> ThemePreference;

    /// The new preference if it changed since the last call, else `None`.
    fn poll(&mut self) -> Option<ThemePreference>;

    /// The same preference, readable without borrowing the watcher.
    ///
    /// The default is a snapshot, which is exact for a watcher that never changes.
    fn handle(&self) -> ThemeHandle {
        ThemeHandle::new(self.preference())
    }
}

/// A watcher that never changes; the sensible default where no host signal exists.
#[derive(Clone, Copy, Debug, Default)]
pub struct FixedTheme {
    pub preference: ThemePreference,
}

impl ThemeWatcher for FixedTheme {
    fn preference(&self) -> ThemePreference {
        self.preference
    }
    fn poll(&mut self) -> Option<ThemePreference> {
        None
    }
}
