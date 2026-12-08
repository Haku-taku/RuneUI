//! A caller-drawn region offered to the engine as one activatable control.

use ui_core::EventHandler;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Focusability, Identity, Interactive, NodeElement,
    ParentElement, RootAttributes, View,
};

use super::{Activation, activate_event};

/// An activatable wrapper around caller content.
///
/// This is the retained counterpart of the legacy `Pressable`: the caller keeps
/// drawing the row, chip or tile, and the control owns only activation and focus.
/// Pointer, keyboard and semantic invocation meet in one callback. The disabled
/// gate removes an inert region from focus and drops its events. The root is a row
/// by default; call [`Self::column`] for a stacked region. A caller that needs a
/// specific role names one with
/// [`NodeElement::role`]; `BUTTON` is the default only when nothing else is stated.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Pressable {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    #[ui(events)]
    on_activate: Option<EventHandler<Activation>>,
    disabled: bool,
    column: bool,
}

impl Pressable {
    pub fn new() -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            on_activate: None,
            disabled: false,
            column: false,
        }
    }

    /// Stack this region's children instead of laying them out in a row.
    pub fn column(mut self) -> Self {
        self.column = true;
        self
    }

    pub fn on_click(mut self, action: impl Fn() + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(move |_| action()));
        self
    }

    pub fn on_activate(mut self, action: impl Fn(Activation) + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(action));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Default for Pressable {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for Pressable {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .role(Role::BUTTON)
            .class("ui-pressable")
            .focusability(if self.on_activate.is_some() {
                Focusability::Sequential
            } else {
                Focusability::None
            })
            .unavailable(self.disabled);
        root = if self.column {
            root.column()
        } else {
            root.row()
        };
        if let Some(action) = &self.on_activate {
            root = activate_event(root, true, true, PRESSABLE_ACTIVATE, action.clone());
        }
        root.child(cx.children())
    }
}

/// The binding id a pressable reports for Space/Enter activation.
///
/// The binding lives on the owner node, so the same id on two regions never shares
/// a handler; it only has to stay stable across frames.
const PRESSABLE_ACTIVATE: &str = "ui.pressable.activate";
