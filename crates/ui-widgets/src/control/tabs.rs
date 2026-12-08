//! A horizontal tab strip under the retained view protocol.

use ui_core::EventHandler;
use ui_core::view::{Callback, Role};
use ui_core::{
    Component, Cx, Focusability, Id, Identity, Interactive, Keyed, NodeElement, ParentElement,
    RootAttributes, Signal, Styled, View,
};

use super::{Icon, activate};

/// One destination in a [`Tabs`] strip.
#[derive(Clone, Debug, PartialEq)]
pub struct TabItem {
    id: Id,
    label: String,
    icon: Option<Icon>,
    disabled: bool,
}

impl TabItem {
    /// A selectable tab whose value is `id`.
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            icon: None,
            disabled: false,
        }
    }

    /// Draw a leading icon inside the tab.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Keep the tab visible but inert.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub const fn id(&self) -> Id {
        self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }
}

/// A tab strip over caller-owned destinations.
///
/// The selected destination is an [`Id`], not a position, so reordering or
/// inserting tabs does not silently retarget the application. Clicking a tab
/// writes `selected` and then emits the optional callback; a disabled tab paints
/// normally but never receives input. The strip owns structure, roles and the
/// `ui-tabs`, `ui-tab`, `label` and `indicator` class contract. Appearance,
/// including the selected underline, stays in the stylesheet.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Tabs {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    selected: Signal<Id>,
    items: Vec<TabItem>,
    #[ui(events)]
    on_select: Option<EventHandler<Id>>,
}

impl Tabs {
    pub fn new(selected: Signal<Id>, items: impl IntoIterator<Item = TabItem>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            selected,
            items: items.into_iter().collect(),
            on_select: None,
        }
    }

    /// Hear a destination after the selected signal has moved.
    pub fn on_select(mut self, action: impl Fn(Id) + 'static) -> Self {
        self.on_select = Some(EventHandler::new(action));
        self
    }
}

impl Component for Tabs {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = self.selected.get();
        let mut root = ui_core::div()
            .row()
            .cross_align(0.0)
            .cross_pos(0.5)
            .class("ui-tabs")
            .role(Role::TAB_LIST);

        for item in &self.items {
            let mut tab = ui_core::div()
                .row()
                .cross_align(0.0)
                .cross_pos(0.5)
                .class("ui-tab")
                .role(Role::TAB)
                .key(item.id)
                .selected(item.id == selected)
                .disabled(item.disabled)
                .focusability(if item.disabled {
                    Focusability::None
                } else {
                    Focusability::Sequential
                });

            if !item.disabled {
                let signal = self.selected.clone();
                let on_select = self.on_select.clone();
                let id = item.id;
                tab = activate(
                    tab,
                    TABS_ACTIVATE,
                    Callback::new(move |()| {
                        if signal.peek() != id {
                            signal.set(id);
                            if let Some(on_select) = &on_select {
                                on_select.emit(id);
                            }
                        }
                    }),
                );
            }

            if let Some(icon) = item.icon {
                tab = tab.child(icon.view());
            }
            tab = tab
                .child(ui_core::text(item.label.clone()).class("label"))
                .child(ui_core::div().class("indicator"));
            root = root.child(tab);
        }

        root
    }
}

/// The binding id a tab reports for Space/Enter activation.
const TABS_ACTIVATE: &str = "ui.tabs.activate";
