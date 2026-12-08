//! A vertical navigation rail under the retained view protocol.

use ui_core::EventHandler;
use ui_core::tree::slot::SlotName;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Focusability, Id, Identity, Interactive, Keyed, NodeElement,
    ParentElement, RootAttributes, Signal, Styled, View,
};

use super::{Activation, Icon, activate_event};

/// One owner-controlled destination, also used by [`NavRail`].
///
/// Root handlers compose context menus and drop targets without a second
/// selection model. Enter activates navigation; Space remains a scrolling key.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct NavRailEntry {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    label: String,
    selected: bool,
    disabled: bool,
    #[ui(events)]
    on_activate: Option<EventHandler<Activation>>,
}

impl NavRailEntry {
    pub const LEADING: SlotName = SlotName::new("leading");
    pub const TRAILING: SlotName = SlotName::new("trailing");

    pub fn new(label: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            label: label.into(),
            selected: false,
            disabled: false,
            on_activate: None,
        }
    }

    /// Project the owner's current destination without changing it on activation.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_activate(mut self, action: impl Fn(Activation) + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(action));
        self
    }

    pub fn on_click(mut self, action: impl Fn() + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(move |_| action()));
        self
    }
}

impl Component for NavRailEntry {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .row()
            .cross_align(0.0)
            .cross_pos(0.5)
            .class("ui-nav-item")
            .role(Role::LIST_ITEM)
            .accessible_name(self.label.clone())
            .selected(self.selected)
            .unavailable(self.disabled)
            .focusability(if self.on_activate.is_some() {
                Focusability::Sequential
            } else {
                Focusability::None
            });
        if let Some(action) = &self.on_activate {
            root = activate_event(root, false, true, "ui.nav.activate", action.clone());
        }
        if let Some(leading) = cx.slot(Self::LEADING) {
            root = root.child(leading);
        }
        root = root
            .child(
                ui_core::text(self.label.clone())
                    .class("label")
                    .class("ui-nav-label"),
            )
            .child(cx.children());
        if let Some(trailing) = cx.slot(Self::TRAILING) {
            root = root.child(trailing);
        }
        root
    }
}

/// One row in a [`NavRail`].
///
/// A header labels the links after it and is never selectable. A link carries the
/// destination id the caller's selected signal uses.
#[derive(Clone, Debug, PartialEq)]
pub enum NavItem {
    Header {
        id: Id,
        label: String,
    },
    Link {
        id: Id,
        label: String,
        icon: Option<Icon>,
        disabled: bool,
    },
}

impl NavItem {
    /// A selectable destination.
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self::Link {
            id,
            label: label.into(),
            icon: None,
            disabled: false,
        }
    }

    /// A non-selectable group label.
    pub fn header(id: Id, label: impl Into<String>) -> Self {
        Self::Header {
            id,
            label: label.into(),
        }
    }

    /// Draw a leading icon. Ignored by a header.
    pub fn icon(self, value: Icon) -> Self {
        match self {
            Self::Link {
                id,
                label,
                disabled,
                ..
            } => Self::Link {
                id,
                label,
                icon: Some(value),
                disabled,
            },
            header => header,
        }
    }

    /// Keep a link visible but inert. Ignored by a header.
    pub fn disabled(self, value: bool) -> Self {
        match self {
            Self::Link {
                id, label, icon, ..
            } => Self::Link {
                id,
                label,
                icon,
                disabled: value,
            },
            header => header,
        }
    }

    pub const fn id(&self) -> Id {
        match self {
            Self::Header { id, .. } | Self::Link { id, .. } => *id,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Header { label, .. } | Self::Link { label, .. } => label,
        }
    }
}

/// A vertical list of destinations, with optional group headings.
///
/// The control owns structure, roles and the `ui-nav-rail`, `ui-nav-item`,
/// `header`, `label` and `icon` class contract. Selection is an [`Id`] so a
/// caller can insert or reorder rows without retargeting its page state. Headers
/// are inert and never become selected.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct NavRail {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    selected: Signal<Id>,
    items: Vec<NavItem>,
    #[ui(events)]
    on_select: Option<EventHandler<Id>>,
}

impl NavRail {
    pub fn new(selected: Signal<Id>, items: impl IntoIterator<Item = NavItem>) -> Self {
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

impl Component for NavRail {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = self.selected.get();
        let mut root = ui_core::div()
            .column()
            .class("ui-nav-rail")
            .role(Role::LIST);

        for item in &self.items {
            match item {
                NavItem::Header { id, label } => {
                    root = root.child(
                        ui_core::text(label.clone())
                            .class("header")
                            .role(Role::HEADING)
                            .key(*id),
                    );
                }
                NavItem::Link {
                    id,
                    label,
                    icon,
                    disabled,
                } => {
                    let signal = self.selected.clone();
                    let on_select = self.on_select.clone();
                    let destination = *id;
                    let mut link = NavRailEntry::new(label.clone())
                        .key(*id)
                        .selected(*id == selected)
                        .disabled(*disabled)
                        .on_click(move || {
                            if signal.peek() != destination {
                                signal.set(destination);
                                if let Some(on_select) = &on_select {
                                    on_select.emit(destination);
                                }
                            }
                        });
                    if let Some(icon) = icon {
                        link = ui_core::Slotted::slot(link, NavRailEntry::LEADING, icon.view());
                    }
                    root = root.child(link);
                }
            }
        }

        root
    }
}
