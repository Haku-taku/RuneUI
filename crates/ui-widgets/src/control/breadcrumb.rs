//! A breadcrumb trail under the retained view protocol.

use ui_core::EventHandler;
use ui_core::view::Role;
use ui_core::{
    Component, Cx, Id, Identity, Keyed, NodeElement, ParentElement, RootAttributes, Styled, View,
};

use super::Link;

/// One step in a [`Breadcrumb`].
#[derive(Clone, Debug, PartialEq)]
pub struct BreadcrumbItem {
    id: Id,
    label: String,
}

impl BreadcrumbItem {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
        }
    }

    pub const fn id(&self) -> Id {
        self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

/// A trail of ancestors ending at the current location.
///
/// The last item is the current location and never receives input. Earlier items
/// become links only when an `on_navigate` callback is present; without one the
/// trail is readable but inert. The control publishes `ui-breadcrumb`,
/// `ui-breadcrumb-item`, `link`, `current` and `separator` classes; the separator
/// glyph and all appearance come from the caller or the stylesheet.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Breadcrumb {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    items: Vec<BreadcrumbItem>,
    separator: String,
    #[ui(events)]
    on_navigate: Option<EventHandler<Id>>,
}

impl Breadcrumb {
    pub fn new(items: impl IntoIterator<Item = BreadcrumbItem>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            items: items.into_iter().collect(),
            separator: "›".into(),
            on_navigate: None,
        }
    }

    /// The text drawn between two items.
    pub fn separator(mut self, separator: impl Into<String>) -> Self {
        self.separator = separator.into();
        self
    }

    /// Make every item before the current one an activatable link.
    pub fn on_navigate(mut self, action: impl Fn(Id) + 'static) -> Self {
        self.on_navigate = Some(EventHandler::new(action));
        self
    }
}

impl Component for Breadcrumb {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .row()
            .cross_align(0.0)
            .cross_pos(0.5)
            .class("ui-breadcrumb")
            .role(Role::NAVIGATION);
        let last = self.items.len().saturating_sub(1);

        for (index, item) in self.items.iter().enumerate() {
            if index > 0 {
                root = root.child(
                    ui_core::text(self.separator.clone())
                        .class("separator")
                        .key(("separator", index)),
                );
            }

            let node: View = if index != last
                && let Some(on_navigate) = &self.on_navigate
            {
                let action = on_navigate.clone();
                let id = item.id;
                Link::new(item.label.clone())
                    .class("ui-breadcrumb-item")
                    .class("link")
                    .key(item.id)
                    .on_click(move || action.emit(id))
                    .into()
            } else {
                let node = ui_core::text(item.label.clone())
                    .class("ui-breadcrumb-item")
                    .key(item.id);
                if index == last {
                    node.class("current")
                } else {
                    node
                }
                .into()
            };
            root = root.child(node);
        }

        root
    }
}
