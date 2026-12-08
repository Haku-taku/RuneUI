//! Localized empty-state content with caller-owned actions.

use ui_core::tree::slot::SlotName;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Identity, Interactive, NodeElement, ParentElement,
    RootAttributes, View,
};

/// A title, optional description and caller-owned empty-state content.
///
/// Loading, failure, retry and task ownership remain application policies.
#[derive(PartialEq, ui_core::Component)]
pub struct EmptyState {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    title: String,
    description: String,
}

impl EmptyState {
    pub const ICON: SlotName = SlotName::new("icon");
    pub const ACTIONS: SlotName = SlotName::new("actions");

    /// Supply a localized title without deriving it from an icon or action.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            title: title.into(),
            description: String::new(),
        }
    }

    /// Add localized explanation without changing the state or its actions.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
}

impl Component for EmptyState {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .column()
            .class("ui-empty-state")
            .role(Role::GROUP)
            .accessible_name(self.title.clone());
        if let Some(icon) = cx.slot(Self::ICON) {
            root = root.child(ui_core::div().class("ui-empty-icon").child(icon));
        }
        root = root.child(ui_core::text(self.title.clone()).class("ui-empty-title"));
        if !self.description.is_empty() {
            root =
                root.child(ui_core::text(self.description.clone()).class("ui-empty-description"));
        }
        root = root.child(cx.children());
        if let Some(actions) = cx.slot(Self::ACTIONS) {
            root = root.child(
                ui_core::div()
                    .row()
                    .class("ui-empty-actions")
                    .child(actions),
            );
        }
        root
    }
}
