//! A persistent boolean action, separate from an expanded disclosure.

use super::{Button, ValueBinding, ValueRequest};
use ui_core::EventHandler;
use ui_core::input::event::Semantics;
use ui_core::{
    Component, ComponentInputs, Cx, Identity, Interactive, NodeElement, ParentElement,
    RootAttributes, Signal, View,
};

#[derive(Clone, PartialEq, ui_core::Component)]
pub struct ToggleButton {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    label: String,
    #[ui(events)]
    value: ValueBinding<bool>,
    disabled: bool,
    read_only: bool,
}

impl ToggleButton {
    pub fn controlled(
        label: impl Into<String>,
        checked: bool,
        request: impl Fn(ValueRequest<bool>) + 'static,
    ) -> Self {
        Self::with_binding(
            label.into(),
            ValueBinding::Controlled {
                value: checked,
                request: EventHandler::new(request),
            },
        )
    }

    pub fn bound(label: impl Into<String>, checked: Signal<bool>) -> Self {
        Self::with_binding(label.into(), ValueBinding::Bound(checked))
    }

    fn with_binding(label: String, value: ValueBinding<bool>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            label,
            value,
            disabled: false,
            read_only: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
}

impl Component for ToggleButton {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let checked = self.value.get();
        let value = self.value.clone();
        let read_only = self.read_only;
        Button::new(self.label.clone())
            .class("ui-toggle-button")
            .checked(checked)
            .semantics(Semantics {
                pressed: Some(checked),
                read_only: Some(read_only),
                ..Default::default()
            })
            .disabled(self.disabled)
            .on_activate(move |activation| {
                if !read_only {
                    value.activate(activation, |before| !before);
                }
            })
            .child(cx.children())
    }
}
