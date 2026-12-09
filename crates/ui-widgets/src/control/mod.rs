//! The framework's generic controls built on the retained `View` protocol.
//!
//! This module is deliberately separate from the older `Decl` controls at the crate
//! root. A control here is one concrete type: its specialized fields, the common
//! capability groups it opts into, and its `Component::view` live together. Callers
//! chain the same `Styled`/`NodeElement`/`Interactive`/`ParentElement` methods as on
//! a primitive, and insertion is the ordinary blanket `From<C: Component>`.
//!
//! This is the reusable layer shared by design-system kits and applications. It
//! must not accept `Style`, `StyleKit`, `pack_of`, a palette or a design-system
//! enum. The generated elements carry classes, roles and semantic custom
//! properties; stylesheets own colour, radius and duration. A caller that has
//! not adopted CSS can still state inline values through the common setters.
//! The kit ships no default UI font; the host's platform UI face is inherited.

mod accordion;
mod badge;
mod breadcrumb;
mod button;
mod callout;
mod card;
mod checkbox;
mod collapsible;
mod combobox;
mod dialog;
mod divider;
mod empty_state;
mod field;
mod grid;
mod icon;
mod icon_button;
mod link;
mod list_box;
mod menu;
mod menu_session;
mod nav_rail;
mod pressable;
mod progress_bar;
mod radio;
mod scroll;
mod segmented;
mod select;
mod slider;
mod split_view;
pub mod style;
mod switch;
mod tabs;
mod text_area;
mod text_field;
mod toggle_button;
mod toolbar;
mod tooltip;
mod tree;
mod virtual_list;

pub use accordion::{Accordion, AccordionItem};
pub use badge::{Badge, StatusTone};
pub use breadcrumb::{Breadcrumb, BreadcrumbItem};
pub use button::{Button, ButtonVariant};
pub use callout::Callout;
pub use card::Card;
pub use checkbox::{CheckState, Checkbox};
pub use collapsible::Collapsible;
pub use combobox::Combobox;
pub use dialog::Dialog;
pub use divider::Divider;
pub use empty_state::EmptyState;
pub use field::{Field, FieldControl};
pub use grid::{Grid, GridCell};
pub use icon::{Icon, IconSet};
pub use icon_button::IconButton;
pub use link::Link;
pub use list_box::{ListBox, SelectOption};
pub use menu::{Menu, MenuButton, MenuEntry, MenuSelection, MenuSurface};
pub use menu_session::MenuEntryFocus;
pub use toggle_button::ToggleButton;
pub use ui_core::input::event::{Activation, ActivationOrigin};

/// A controlled value proposal; the owner remains the only writer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValueRequest<T> {
    pub before: T,
    pub proposed: T,
    pub activation: Activation,
}

#[derive(Clone, PartialEq)]
enum ValueBinding<T: Clone + 'static> {
    Bound(ui_core::Signal<T>),
    Controlled {
        value: T,
        request: ui_core::EventHandler<ValueRequest<T>>,
    },
}

impl<T: Clone + PartialEq + 'static> ui_core::EventProps for ValueBinding<T> {
    fn bind_events(&self, bindings: &mut ui_core::EventBindings, field: ui_core::Id) -> Self {
        match self {
            Self::Bound(signal) => Self::Bound(signal.clone()),
            Self::Controlled { value, request } => Self::Controlled {
                value: value.clone(),
                request: bindings.nested(field, |bindings| {
                    request.bind_events(bindings, ui_core::Id::str("request"))
                }),
            },
        }
    }

    fn same_view(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Bound(left), Self::Bound(right)) => left == right,
            (Self::Controlled { value: left, .. }, Self::Controlled { value: right, .. }) => {
                left == right
            }
            _ => false,
        }
    }
}

impl<T: Clone + 'static> ValueBinding<T> {
    fn get(&self) -> T {
        match self {
            Self::Bound(signal) => signal.get(),
            Self::Controlled { value, .. } => value.clone(),
        }
    }

    fn activate(&self, activation: Activation, proposed: impl FnOnce(T) -> T) {
        let before = match self {
            Self::Bound(signal) => signal.peek(),
            Self::Controlled { value, .. } => value.clone(),
        };
        let value = proposed(before.clone());
        match self {
            Self::Bound(signal) => signal.set(value),
            Self::Controlled { request, .. } => {
                request.emit(ValueRequest {
                    before,
                    proposed: value,
                    activation,
                });
            }
        }
    }
}

pub use nav_rail::{NavItem, NavRail, NavRailEntry};
pub use pressable::Pressable;
pub use progress_bar::ProgressBar;
pub use radio::{Radio, RadioGroup, RadioItem};
pub use scroll::{
    RowHeights, RowWindow, Scroll, ScrollAxis, Scrollbar, ScrollbarConf, ScrollbarStyle,
    ScrollbarVisibility, thumb_geometry,
};
pub use segmented::{SegmentItem, Segmented};
pub use select::Select;
pub use slider::{Slider, snap as slider_snap};
pub use split_view::SplitView;
pub use switch::Switch;
pub use tabs::{TabItem, Tabs};
pub use text_area::TextArea;
pub use text_field::TextField;
pub use toolbar::{Toolbar, ToolbarItem};
pub use tooltip::Tooltip;
pub use tree::{Tree, TreeItem};
pub use virtual_list::{VirtualGrid, VirtualItems, VirtualList};

use ui_core::input::event::ActivationKeys;
use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::view::Callback;
use ui_core::{Interactive, Key, Modifiers};

pub(crate) fn activate_event<N: Interactive>(
    node: N,
    space: bool,
    enter: bool,
    shortcut: &'static str,
    action: ui_core::EventHandler<Activation>,
) -> N {
    activate_action(
        node,
        space,
        enter,
        shortcut,
        Callback::new(move |value| action.emit(value)),
    )
}

pub(crate) fn activate<N: Interactive>(node: N, shortcut: &'static str, action: Callback<()>) -> N {
    activate_action(
        node,
        true,
        true,
        shortcut,
        Callback::new(move |_| action.emit(())),
    )
}

pub(crate) fn activate_action<N: Interactive>(
    mut node: N,
    space: bool,
    enter: bool,
    shortcut: &'static str,
    action: Callback<Activation>,
) -> N {
    let shortcut = ShortcutId(shortcut);
    if space {
        node = node.shortcut(KeyChord::new(Key::Space, Modifiers::NONE), shortcut);
    }
    if enter {
        node = node.shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), shortcut);
    }
    node = node.activation_keys(ActivationKeys {
        shortcut,
        space,
        enter,
    });
    let clicked = action.clone();
    let keyed = action.clone();
    node.on(EventKind::Click, move |event| {
        if let Some(activation) = event.claim_activation(ActivationOrigin::Pointer) {
            clicked.emit(activation);
        }
    })
    .on(EventKind::Shortcut, move |event| {
        if event.shortcut == Some(shortcut)
            && !matches!(event.event, ui_core::Event::KeyRepeated { .. })
            && let Some(activation) = event.claim_activation(ActivationOrigin::Keyboard)
        {
            keyed.emit(activation);
        }
    })
    .on(EventKind::Activate, move |event| {
        if (matches!(event.event, ui_core::Event::KeyPressed { key: Key::Enter }) && !enter)
            || (matches!(event.event, ui_core::Event::KeyPressed { key: Key::Space }) && !space)
        {
            return;
        }
        let origin = if matches!(
            event.event,
            ui_core::Event::KeyPressed { .. }
                | ui_core::Event::KeyRepeated { .. }
                | ui_core::Event::KeyReleased { .. }
        ) {
            ActivationOrigin::Keyboard
        } else {
            ActivationOrigin::Semantic
        };
        if !matches!(event.event, ui_core::Event::KeyRepeated { .. })
            && let Some(activation) = event.claim_activation(origin)
        {
            action.emit(activation);
        }
    })
}

/// One custom property in an inline style, for a part whose geometry the
/// stylesheet cannot derive from the element tree (a progress percentage, a
/// pointer position during a drag).
pub(crate) fn custom_property(name: &'static str, value: &str) -> ui_css::Declaration {
    ui_css::Declaration::Custom(ui_css::CustomPropertyDeclaration::new(
        name.into(),
        ui_css::CustomPropertyValue::Tokens(
            ui_css::TokenList::parse(value).expect("control custom property value"),
        ),
    ))
}
