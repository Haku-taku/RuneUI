//! A non-interactive content surface with caller-owned sections.

use ui_core::tree::slot::SlotName;
use ui_core::{
    Component, ComponentInputs, Cx, Identity, NodeElement, ParentElement, RootAttributes, View,
};

/// Related content and actions, without implicit activation or focus.
#[derive(PartialEq, ui_core::Component)]
pub struct Card {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
}

impl Card {
    pub const HEADER: SlotName = SlotName::new("header");
    pub const FOOTER: SlotName = SlotName::new("footer");

    pub fn new() -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
        }
    }
}

impl Default for Card {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for Card {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div().column().class("ui-card");
        if let Some(header) = cx.slot(Self::HEADER) {
            root = root.child(
                ui_core::div()
                    .column()
                    .class("ui-card-header")
                    .child(header),
            );
        }
        root = root.child(
            ui_core::div()
                .column()
                .class("ui-card-body")
                .child(cx.children()),
        );
        if let Some(footer) = cx.slot(Self::FOOTER) {
            root = root.child(ui_core::div().row().class("ui-card-footer").child(footer));
        }
        root
    }
}
