//! Persistent explanatory content with optional caller-owned actions.

use ui_core::tree::slot::SlotName;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Identity, Interactive, NodeElement, ParentElement,
    RootAttributes, View,
};

use super::StatusTone;

/// A static message surface; lifetime and dismissal belong to its owner.
///
/// Severity is visual. The default group role does not imply a live announcement.
#[derive(PartialEq, ui_core::Component)]
pub struct Callout {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    title: String,
    tone: StatusTone,
}

impl Callout {
    pub const ICON: SlotName = SlotName::new("icon");
    pub const ACTIONS: SlotName = SlotName::new("actions");

    /// Supply a localized title that remains available without colour or an icon.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            title: title.into(),
            tone: StatusTone::Information,
        }
    }

    pub fn tone(mut self, tone: StatusTone) -> Self {
        self.tone = tone;
        self
    }
}

impl Component for Callout {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .row()
            .class("ui-callout")
            .class(self.tone.class())
            .role(Role::GROUP)
            .accessible_name(self.title.clone());
        if let Some(icon) = cx.slot(Self::ICON) {
            root = root.child(ui_core::div().class("ui-callout-icon").child(icon));
        }
        let mut content = ui_core::div()
            .column()
            .class("ui-callout-content")
            .child(ui_core::text(self.title.clone()).class("ui-callout-title"))
            .child(
                ui_core::div()
                    .column()
                    .class("ui-callout-body")
                    .child(cx.children()),
            );
        if let Some(actions) = cx.slot(Self::ACTIONS) {
            content = content.child(
                ui_core::div()
                    .row()
                    .class("ui-callout-actions")
                    .child(actions),
            );
        }
        root.child(content)
    }
}
