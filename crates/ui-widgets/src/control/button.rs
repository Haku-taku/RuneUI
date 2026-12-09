//! A push button under the retained view protocol.

use ui_core::EventHandler;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, Focusability, Identity, Interactive, NodeElement,
    ParentElement, PointerFocus, RootAttributes, Styled, View,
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
            .pointer_focus(PointerFocus::PreserveEditor)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::view::{FocusScope, InitialFocus};
    use ui_core::{Event, PointerButton, TextInput};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    #[test]
    fn a_command_press_keeps_an_editor_focus_and_caret() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        frame.set_style_pass(
            Some(Rc::new(ui_platform::CssStyleResolver::new())),
            Some(ui_platform::style_pass::root_style_env(
                None,
                Some(&super::super::style::style_env()),
            )),
        );
        let editor = ui_core::ElementRef::new();
        let button = ui_core::ElementRef::new();
        let typed = Rc::new(RefCell::new(Vec::new()));
        let clicked = Rc::new(RefCell::new(0));
        let build = |frame: &mut TemplateFrame, time| {
            let typed = Rc::clone(&typed);
            let clicked = Rc::clone(&clicked);
            frame.build((300, 200), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(
                        FocusScope::new().initial_focus(InitialFocus::First).child(
                            TextInput::new()
                                .bind(&editor)
                                .text_value("a")
                                .on_input(move |text| typed.borrow_mut().push(text))
                                .width(200.0)
                                .height(30.0),
                        ),
                    )
                    .child(
                        Button::new("Save")
                            .bind(&button)
                            .width(120.0)
                            .height(40.0)
                            .on_click(move || *clicked.borrow_mut() += 1),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        let center = ui_core::Point::new(60.0, 50.0);
        frame.handle(&Event::PointerPressed {
            pos: center,
            button: PointerButton::Primary,
        });
        frame.handle(&Event::PointerReleased {
            pos: center,
            button: PointerButton::Primary,
        });
        assert_eq!(*clicked.borrow(), 1, "the button still activates");
        frame.handle(&Event::Text("b".into()));
        assert_eq!(
            typed.borrow().last().map(String::as_str),
            Some("ab"),
            "typing continues in the editor after the command press"
        );
    }
}
