//! Stable-key disclosure collections with single or multiple expansion.

use ui_core::EventHandler;
use ui_core::view::Child;
use ui_core::{
    Component, Cx, Id, Identity, Interactive, Keyed, NodeElement, ParentElement, RootAttributes,
    Signal, View,
};

use super::{Collapsible, ValueBinding, ValueRequest};

/// One localized heading and its caller-owned content.
#[derive(Clone, PartialEq)]
pub struct AccordionItem {
    id: Id,
    label: String,
    disabled: bool,
    children: Vec<Child>,
}

impl AccordionItem {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            disabled: false,
            children: Vec::new(),
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl ParentElement for AccordionItem {
    fn push_child(&mut self, child: Child) {
        self.children.push(child);
    }
}

#[derive(Clone, PartialEq)]
enum Expansion {
    Single(ValueBinding<Option<Id>>),
    Multiple(ValueBinding<Vec<Id>>),
}

impl ui_core::EventProps for Expansion {
    fn bind_events(&self, bindings: &mut ui_core::EventBindings, field: Id) -> Self {
        bindings.nested(field, |bindings| match self {
            Self::Single(value) => Self::Single(value.bind_events(bindings, Id::str("single"))),
            Self::Multiple(value) => {
                Self::Multiple(value.bind_events(bindings, Id::str("multiple")))
            }
        })
    }

    fn same_view(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Single(left), Self::Single(right)) => left.same_view(right),
            (Self::Multiple(left), Self::Multiple(right)) => left.same_view(right),
            _ => false,
        }
    }
}

/// A stack of disclosure headings, all in ordinary sequential focus order.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Accordion {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    name: String,
    #[ui(events)]
    expansion: Expansion,
    items: Vec<AccordionItem>,
    disabled: bool,
    read_only: bool,
    heading_level: u8,
}

impl Accordion {
    pub fn single(
        name: impl Into<String>,
        expanded: Signal<Option<Id>>,
        items: impl IntoIterator<Item = AccordionItem>,
    ) -> Self {
        Self::new(
            name.into(),
            Expansion::Single(ValueBinding::Bound(expanded)),
            items,
        )
    }

    pub fn single_controlled(
        name: impl Into<String>,
        expanded: Option<Id>,
        items: impl IntoIterator<Item = AccordionItem>,
        request: impl Fn(ValueRequest<Option<Id>>) + 'static,
    ) -> Self {
        Self::new(
            name.into(),
            Expansion::Single(ValueBinding::Controlled {
                value: expanded,
                request: EventHandler::new(request),
            }),
            items,
        )
    }

    pub fn multiple(
        name: impl Into<String>,
        expanded: Signal<Vec<Id>>,
        items: impl IntoIterator<Item = AccordionItem>,
    ) -> Self {
        Self::new(
            name.into(),
            Expansion::Multiple(ValueBinding::Bound(expanded)),
            items,
        )
    }

    pub fn multiple_controlled(
        name: impl Into<String>,
        expanded: Vec<Id>,
        items: impl IntoIterator<Item = AccordionItem>,
        request: impl Fn(ValueRequest<Vec<Id>>) + 'static,
    ) -> Self {
        Self::new(
            name.into(),
            Expansion::Multiple(ValueBinding::Controlled {
                value: expanded,
                request: EventHandler::new(request),
            }),
            items,
        )
    }

    fn new(
        name: String,
        expansion: Expansion,
        items: impl IntoIterator<Item = AccordionItem>,
    ) -> Self {
        let mut unique = Vec::new();
        for item in items {
            if unique
                .iter()
                .any(|previous: &AccordionItem| previous.id == item.id)
            {
                log::warn!("Accordion ignores a duplicate item key: {:?}", item.id);
            } else {
                unique.push(item);
            }
        }
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            name,
            expansion,
            items: unique,
            disabled: false,
            read_only: false,
            heading_level: 3,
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

    /// Match the surrounding document's heading hierarchy; the default is 3.
    pub fn heading_level(mut self, level: u8) -> Self {
        self.heading_level = level.max(1);
        self
    }
}

impl Component for Accordion {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .column()
            .class("ui-accordion")
            .role(ui_core::view::Role::GROUP)
            .accessible_name(self.name.clone())
            .unavailable(self.disabled);
        for item in &self.items {
            let key = item.id;
            let expanded = match &self.expansion {
                Expansion::Single(value) => value.get() == Some(key),
                Expansion::Multiple(value) => value.get().contains(&key),
            };
            let expansion = self.expansion.clone();
            root = root.child(
                Collapsible::controlled(item.label.clone(), expanded, move |request| {
                    match &expansion {
                        Expansion::Single(value) => {
                            value.activate(request.activation, |_| request.proposed.then_some(key))
                        }
                        Expansion::Multiple(value) => {
                            value.activate(request.activation, |mut keys| {
                                keys.retain(|current| *current != key);
                                if request.proposed {
                                    keys.push(key);
                                }
                                keys
                            })
                        }
                    }
                })
                .key(key)
                .heading_level(self.heading_level)
                .disabled(item.disabled)
                .read_only(self.read_only)
                .children(item.children.iter().cloned()),
            );
        }
        root
    }
}
