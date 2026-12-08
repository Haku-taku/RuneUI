//! A non-interactive visual separator.

use ui_core::view::Role;
use ui_core::{Component, Cx, Identity, NodeElement, RootAttributes, View};

/// Separate adjacent content without adding an input or focus target.
#[derive(PartialEq, ui_core::Component)]
pub struct Divider {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    vertical: bool,
}

impl Divider {
    /// A horizontal rule whose width follows its container.
    pub fn new() -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            vertical: false,
        }
    }

    /// A vertical rule; the containing row supplies its height.
    pub fn vertical() -> Self {
        Self {
            vertical: true,
            ..Self::new()
        }
    }
}

impl Default for Divider {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for Divider {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let root = ui_core::div().class("ui-divider").role(Role::SEPARATOR);
        if self.vertical {
            root.class("vertical")
        } else {
            root
        }
    }
}
