//! A named button with caller-supplied icon content.

use super::{Activation, Button};
use ui_core::{Component, ComponentInputs, Cx, Identity, ParentElement, RootAttributes, View};
use ui_core::{Interactive, NodeElement};

#[derive(Clone, PartialEq, ui_core::Component)]
pub struct IconButton {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    #[ui(events)]
    button: Button,
    icon: Option<ui_core::view::Child>,
}

impl IconButton {
    pub fn new(accessible_name: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            button: Button::new("").accessible_name(accessible_name),
            icon: None,
        }
    }

    pub fn icon(mut self, content: impl Into<ui_core::view::Child>) -> Self {
        self.icon = Some(content.into());
        self
    }

    pub fn on_activate(mut self, action: impl Fn(Activation) + 'static) -> Self {
        self.button = self.button.on_activate(action);
        self
    }

    pub fn on_click(mut self, action: impl Fn() + 'static) -> Self {
        self.button = self.button.on_click(action);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.button = self.button.disabled(disabled);
        self
    }
}

impl Component for IconButton {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        // Reusing Button keeps the intrinsic action and its availability in one place.
        let mut button = self.button.clone().class("ui-icon-button");
        if let Some(icon) = &self.icon {
            button = button.child(icon.clone());
        }
        button.child(cx.children())
    }
}
