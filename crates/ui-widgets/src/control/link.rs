//! An owner-handled navigation action with link keyboard behavior.

use ui_core::EventHandler;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Focusability, Identity, Interactive, NodeElement,
    ParentElement, RootAttributes, Styled, View,
};

use super::{Activation, activate_event};

/// A named navigation target; the owner performs the actual navigation.
///
/// Enter, primary click and semantic activation share one action. Space stays
/// available to the surrounding scroll surface. The control opens no URL itself.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Link {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    label: String,
    #[ui(events)]
    on_activate: Option<EventHandler<Activation>>,
    disabled: bool,
}

impl Link {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            label: label.into(),
            on_activate: None,
            disabled: false,
        }
    }

    /// Replace the sole navigation action.
    pub fn on_activate(mut self, action: impl Fn(Activation) + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(action));
        self
    }

    /// Set the same action slot without invocation metadata.
    pub fn on_click(mut self, action: impl Fn() + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(move |_| action()));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for Link {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .row()
            .cross_pos(0.5)
            .role(Role::LINK)
            .class("ui-link")
            .accessible_name(self.label.clone())
            .unavailable(self.disabled)
            .focusability(if self.on_activate.is_some() {
                Focusability::Sequential
            } else {
                Focusability::None
            });
        if let Some(action) = &self.on_activate {
            root = activate_event(root, false, true, "ui.link.activate", action.clone());
        }
        root.child(ui_core::text(self.label.clone()).class("ui-link-label"))
            .child(cx.children())
    }
}
