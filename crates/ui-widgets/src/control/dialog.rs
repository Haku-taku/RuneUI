//! Dialog composition over the engine's existing popup and focus policies.

use ui_core::EventHandler;
use ui_core::layout::{JustifyContent, Presentation};
use ui_core::tree::slot::SlotName;
use ui_core::view::{InitialFocus, Popup, PopupDismissReason, RestoreFocus, Role};
use ui_core::{
    Component, ComponentInputs, Cx, ElementRef, Id, Identity, Interactive, NodeElement,
    ParentElement, RootAttributes, Styled, View,
};

/// An owner-mounted dialog with a localized title, body and optional actions.
///
/// Removing it closes the session. Close callbacks request that owner change;
/// this control never owns a second open state or infers an Enter action.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Dialog {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    title: String,
    modal: bool,
    presentation: Presentation,
    initial_focus: InitialFocus,
    restore_focus: RestoreFocus,
    dismiss_on_escape: bool,
    dismiss_on_outside_press: bool,
    #[ui(events)]
    on_close: Option<EventHandler<PopupDismissReason>>,
}

impl Dialog {
    /// Custom title content, named by the localized string passed to `new`.
    pub const TITLE: SlotName = SlotName::new("title");
    /// Caller-owned actions, in their supplied order.
    pub const ACTIONS: SlotName = SlotName::new("actions");

    /// Start a modal in-surface dialog with first-focus and caller restoration.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            title: title.into(),
            modal: true,
            presentation: Presentation::Parent,
            initial_focus: InitialFocus::First,
            restore_focus: RestoreFocus::Previous,
            dismiss_on_escape: true,
            dismiss_on_outside_press: false,
            on_close: None,
        }
    }

    /// Let the engine constrain input and sequential focus to this dialog.
    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// Prefer parent-surface or host-managed presentation when supported.
    ///
    /// Use `Presentation::Window` for a native dialog whose placement the window
    /// manager owns. `Platform` requests an anchored popup surface instead.
    pub fn prefer_presentation(mut self, presentation: Presentation) -> Self {
        self.presentation = presentation;
        self
    }

    /// Compatibility spelling for [`Self::prefer_presentation`].
    pub fn presentation(self, presentation: Presentation) -> Self {
        self.prefer_presentation(presentation)
    }

    /// Override entry focus, for example with the least destructive action.
    pub fn initial_focus(mut self, target: impl Into<InitialFocus>) -> Self {
        self.initial_focus = target.into();
        self
    }

    /// Override the engine's caller-focus restoration policy.
    pub fn restore_focus(mut self, target: impl Into<RestoreFocus>) -> Self {
        self.restore_focus = target.into();
        self
    }

    /// Permit an Escape close request after inner input ownership is resolved.
    pub fn dismiss_on_escape(mut self, enabled: bool) -> Self {
        self.dismiss_on_escape = enabled;
        self
    }

    /// Opt into outside-press close requests; confirmations default to false.
    pub fn dismiss_on_outside_press(mut self, enabled: bool) -> Self {
        self.dismiss_on_outside_press = enabled;
        self
    }

    /// Request closure without mutating the owner's state implicitly.
    pub fn on_close(mut self, action: impl Fn(PopupDismissReason) + 'static) -> Self {
        self.on_close = Some(EventHandler::new(action));
        self
    }
}

impl Component for Dialog {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let title = cx
            .use_signal(Id::str("ui-dialog/title"), ElementRef::new)
            .get();
        if self.title.trim().is_empty() {
            log::warn!("Dialog requires a nonempty localized title");
        }
        let mut heading = ui_core::div()
            .class("ui-dialog-title")
            .role(Role::HEADING)
            .bind(&title)
            .accessible_name(self.title.clone());
        heading = match cx.slot(Self::TITLE) {
            Some(content) => heading.child(content),
            None => heading.child(ui_core::text(self.title.clone())),
        };
        let mut popup = Popup::centered()
            .class("ui-dialog")
            .role(Role::DIALOG)
            .accessible_name(self.title.clone())
            .labelled_by([title])
            .modal(self.modal)
            .presentation(self.presentation)
            .window_title(self.title.clone())
            .initial_focus(self.initial_focus.clone())
            .restore_focus(self.restore_focus.clone())
            .dismiss_on_escape(self.dismiss_on_escape)
            .dismiss_on_outside_press(self.dismiss_on_outside_press)
            .child(heading)
            .child(
                ui_core::div()
                    .column()
                    .class("ui-dialog-body")
                    .child(cx.children()),
            );
        if let Some(actions) = cx.slot(Self::ACTIONS) {
            popup = popup.child(
                ui_core::div()
                    .row()
                    .class("ui-dialog-actions")
                    .justify_content(JustifyContent::End)
                    .cross_align(0.0)
                    .cross_pos(0.5)
                    .child(actions),
            );
        }
        if let Some(action) = &self.on_close {
            popup = popup.on_dismiss_event(action.clone());
        }
        popup
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Button;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::view::FocusScope;
    use ui_core::{Event, Key, Modifiers, Signal, Slotted};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    #[test]
    fn modal_dialog_loops_tab_closes_on_escape_and_restores_the_invoker() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        frame.set_style_pass(
            Some(Rc::new(ui_platform::CssStyleResolver::new())),
            Some(ui_platform::style_pass::root_style_env(
                None,
                Some(&crate::control::style::style_env()),
            )),
        );
        let open = Signal::new(frame.signals(), Id::str("dialog-open"), || false);
        let trigger = ElementRef::new();
        let first = Rc::new(RefCell::new(0));
        let second = Rc::new(RefCell::new(0));
        let build = |frame: &mut TemplateFrame, time| {
            let open_for_trigger = open.clone();
            let open_for_close = open.clone();
            let first = Rc::clone(&first);
            let second = Rc::clone(&second);
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                let is_open = open.get();
                View::column()
                    .child(
                        FocusScope::new()
                            .initial_focus(ui_core::view::InitialFocus::First)
                            .child(
                                Button::new("Open")
                                    .bind(&trigger)
                                    .on_click(move || open_for_trigger.set(true)),
                            )
                            .child_if(is_open, || {
                                Dialog::new("Dialog")
                                    .on_close(move |_| open_for_close.set(false))
                                    .child(ui_core::text("Body"))
                                    .slot(
                                        Dialog::ACTIONS,
                                        View::row()
                                            .child(
                                                Button::new("First")
                                                    .on_click(move || *first.borrow_mut() += 1),
                                            )
                                            .child(
                                                Button::new("Second")
                                                    .on_click(move || *second.borrow_mut() += 1),
                                            ),
                                    )
                            }),
                    )
                    .into()
            });
        };

        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        build(&mut frame, 0.1);
        assert!(open.get(), "the invoker opened the dialog");

        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            *first.borrow(),
            1,
            "the dialog starts at its first sequential target"
        );
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(*second.borrow(), 1, "Tab stays inside the modal");
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(*first.borrow(), 2, "Tab loops at the end of the modal");
        frame.handle(&Event::Modifiers(Modifiers {
            shift: true,
            ..Modifiers::NONE
        }));
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::Modifiers(Modifiers::NONE));
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            *second.borrow(),
            2,
            "Shift+Tab loops backwards inside the modal"
        );

        frame.handle(&Event::KeyPressed { key: Key::Escape });
        build(&mut frame, 0.2);
        assert!(!open.get(), "Escape requests the owner to close the dialog");
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        build(&mut frame, 0.3);
        assert!(
            open.get(),
            "closing restores focus to the button that opened the dialog"
        );
    }
}
