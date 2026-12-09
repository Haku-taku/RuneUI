//! Input events, hit testing, routing, gestures and platform data.

pub mod change;
pub mod clipboard;
pub mod dnd;
pub mod drag;
pub mod edit;
pub mod embedded;
pub mod event;
pub mod handlers;
pub mod hit;
pub mod ime;
pub mod indication;
pub mod router;
pub mod scroll;
pub mod sense;
pub mod shortcut;

/// Whether an element can receive explicit focus and sequential keyboard focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focusability {
    /// Follow the existing Sense::FOCUSABLE declaration.
    #[default]
    Auto,
    /// Disallow focus, including an existing Sense::FOCUSABLE declaration.
    None,
    /// Accept pointer and explicit focus without joining sequential navigation.
    Programmatic,
    /// Accept explicit focus and join sequential keyboard navigation.
    Sequential,
}

/// How a primary press resolves logical focus for a control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerFocus {
    /// Focus the nearest focusable ancestor of the hit target.
    #[default]
    Nearest,
    /// Keep focus in an editor that already owns it.
    PreserveEditor,
}

/// Host-provided limits for continuing a pointer button's click sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerTiming {
    pub multi_click: std::time::Duration,
    pub multi_click_slop: f32,
}

impl Default for PointerTiming {
    fn default() -> Self {
        Self {
            multi_click: std::time::Duration::from_millis(500),
            multi_click_slop: 4.0,
        }
    }
}
