//! A push button under the retained view protocol.

use ui_core::EventHandler;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Focusability, Identity, Interactive, NodeElement,
    ParentElement, RootAttributes, Styled, View,
};

use super::icon::Icon;
use super::{Activation, activate_event};

/// The visual family a button belongs to.
///
/// This is a class, not behaviour: a stylesheet decides what `filled`, `tonal` or
/// `ghost` paints. A kit may add its own variant through [`Button::class`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    /// The caller's default; exactly the class `ui-button`.
    #[default]
    Default,
    Filled,
    Tonal,
    Outlined,
    Text,
    Ghost,
}

impl ButtonVariant {
    pub const fn class(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Filled => Some("filled"),
            Self::Tonal => Some("tonal"),
            Self::Outlined => Some("outlined"),
            Self::Text => Some("text"),
            Self::Ghost => Some("ghost"),
        }
    }
}

/// One push button.
///
/// The control owns activation, focus and disabled semantics. It does not choose
/// colours, radii or motion: those come from `.class(..)` rules or inline setters.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Button {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    label: String,
    leading: Option<Icon>,
    variant: ButtonVariant,
    #[ui(events)]
    on_activate: Option<EventHandler<Activation>>,
    disabled: bool,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            label: label.into(),
            leading: None,
            variant: ButtonVariant::Default,
            on_activate: None,
            disabled: false,
        }
    }

    pub fn leading(mut self, icon: Icon) -> Self {
        self.leading = Some(icon);
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn on_click(mut self, action: impl Fn() + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(move |_| action()));
        self
    }

    pub fn on_activate(mut self, action: impl Fn(Activation) + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(action));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for Button {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .row()
            .cross_align(0.0)
            .cross_pos(0.5)
            .role(Role::BUTTON)
            .class("ui-button")
            .accessible_name(self.label.clone())
            .focusability(if self.on_activate.is_some() {
                Focusability::Sequential
            } else {
                Focusability::None
            })
            .unavailable(self.disabled);
        if let Some(class) = self.variant.class() {
            root = root.class(class);
        }
        if let Some(action) = &self.on_activate {
            root = activate_event(root, true, true, BUTTON_ACTIVATE, action.clone());
        }
        if let Some(icon) = self.leading {
            root = root.child(icon.view());
        }
        if !self.label.is_empty() {
            root = root.child(ui_core::text(self.label.clone()).class("ui-button-label"));
        }
        root = root.child(cx.children());
        root
    }
}

/// The binding id a button reports for Space/Enter activation.
///
/// The owner node already selects the button, so ids only need to be stable across
/// frames; two buttons with the same id never share a handler.
const BUTTON_ACTIVATE: &str = "ui.button.activate";
