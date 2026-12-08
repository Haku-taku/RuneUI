//! Short, non-interactive status labels.

use ui_core::{Component, Cx, Identity, NodeElement, ParentElement, RootAttributes, View};

/// Visual emphasis shared by status labels and callouts.
///
/// A tone never requests an announcement or changes input routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusTone {
    #[default]
    Neutral,
    Information,
    Success,
    Warning,
    Danger,
}

impl StatusTone {
    pub(super) const fn class(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Information => "information",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Danger => "danger",
        }
    }
}

/// A caller-localized text label, without implicit truncation or count capping.
#[derive(PartialEq, ui_core::Component)]
pub struct Badge {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    label: String,
    tone: StatusTone,
}

impl Badge {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            label: label.into(),
            tone: StatusTone::Neutral,
        }
    }

    pub fn tone(mut self, tone: StatusTone) -> Self {
        self.tone = tone;
        self
    }
}

impl Component for Badge {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        ui_core::div()
            .row()
            .class("ui-badge")
            .class(self.tone.class())
            .child(ui_core::text(self.label.clone()))
    }
}
