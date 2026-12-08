//! The host an app runs on: one window backend per target, behind one name.
//!
//! An app depends on this crate and never names `ui-platform-wayland` or
//! `ui-platform-win32`. Which backend exists is the target tables' decision; the re-exports
//! below are the only place that choice appears, and app code writes none.
//!
//! Picking a backend is not the same as picking a capability. What one host can answer and
//! the other cannot is a runtime question, and the backend answers it with `Option` — a
//! frame rate, a dma-buf count — rather than by not existing.

mod application;
mod webview_ext;
pub use application::*;
pub mod compat;
pub use webview_ext::{WebViewHostExt, WebViewSurfaceExt};

#[cfg(unix)]
pub use ui_platform_wayland::{
    PortalThemeWatcher as ThemeWatch, Session, WaylandBackend as HostBackend, allow_debugger,
};

#[cfg(windows)]
pub use ui_platform_win32::{
    Session, Win32Backend as HostBackend, Win32ThemeWatcher as ThemeWatch, allow_debugger,
};

// The options and the turn belong to the portable contract, not to a backend: restating them
// on the platform side would give one app two structs that drift apart.
pub use ui_platform::{HostSession, SessionOptions, Tick};
pub use ui_webview as webview;

// Options and shared window vocabulary belong to the portable contract. The per-window
// author trait and its context live in `compat` until their callers migrate.
pub use ui_platform::app::{
    AppOptions, Capabilities, CloseReason, LanguagePolicy, MotionPolicy, QuitPolicy,
    RendererOptions, Script, ThemePolicy, TrayHandle, WindowId, WindowOptions,
};
// The notification area's vocabulary: an app builds an icon and a menu here and names them
// in `AppCtx::add_tray`, without reaching into the portable crate.
pub use ui_platform::host::FontFace;
pub use ui_platform::theme::{ThemeHandle, ThemePreference as HostThemePreference};
pub use ui_platform::tray::{Icon, Menu, MenuEntry, TrayEvent, TrayId};
pub use ui_platform::window::{
    Anchor, AutoHide, ColourPolicy, Constraint, ExclusiveZone, KeyboardMode, Layer, LayerSpec,
    SurfaceRole, SurfaceSpec,
};

// The classic shell menu is a capability, not a backend choice: the portable row and host
// contracts are re-exported so an app needs only this crate to name them.
pub use ui_platform::shell_menu::{ShellMenuHost, ShellMenuRow};

/// The process's backend, opened.
///
/// A Wayland session has a display connection to make, so this can fail there; on Windows
/// the message queue already belongs to the thread, so nothing is opened.
pub fn connect() -> Result<HostBackend, String> {
    #[cfg(unix)]
    {
        ui_platform_wayland::WaylandBackend::connect().map_err(|error| error.to_string())
    }
    #[cfg(windows)]
    {
        Ok(ui_platform_win32::Win32Backend::new())
    }
}

// A target with no backend is a missing host, not a missing import; say which one it is.
#[cfg(not(any(unix, windows)))]
compile_error!("ui-host has no window backend for this target");
