//! One disclosure with a caller-owned expanded value.

use ui_core::EventHandler;
use ui_core::input::event::Semantics;
use ui_core::view::Role;
use ui_core::{
    Component, ComponentInputs, Cx, ElementRef, Id, Identity, Interactive, NodeElement,
    ParentElement, RootAttributes, Signal, View,
};

use super::{Button, Icon, IconSet, ValueBinding, ValueRequest};

/// A disclosure button followed by its expanded content.
///
/// Collapsed content stays mounted for reversible layout transitions, without input.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Collapsible {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children)]
    inputs: ComponentInputs,
    label: String,
    #[ui(events)]
    expanded: ValueBinding<bool>,
    disabled: bool,
    read_only: bool,
    heading_level: Option<u8>,
}

impl Collapsible {
    pub fn bound(label: impl Into<String>, expanded: Signal<bool>) -> Self {
        Self::with_binding(label.into(), ValueBinding::Bound(expanded))
    }

    pub fn controlled(
        label: impl Into<String>,
        expanded: bool,
        request: impl Fn(ValueRequest<bool>) + 'static,
    ) -> Self {
        Self::with_binding(
            label.into(),
            ValueBinding::Controlled {
                value: expanded,
                request: EventHandler::new(request),
            },
        )
    }

    fn with_binding(label: String, expanded: ValueBinding<bool>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            label,
            expanded,
            disabled: false,
            read_only: false,
            heading_level: None,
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

    pub(crate) fn heading_level(mut self, level: u8) -> Self {
        self.heading_level = Some(level.max(1));
        self
    }
}

impl Component for Collapsible {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let expanded = self.expanded.get();
        let body = cx
            .use_signal(Id::str("ui-disclosure/body"), ElementRef::new)
            .get();
        let trigger = cx
            .use_signal(Id::str("ui-disclosure/trigger"), ElementRef::new)
            .get();
        let trigger_id = Id::of((cx.scope(), "ui-disclosure/trigger"));
        let value = self.expanded.clone();
        let read_only = self.read_only;
        let button = Button::new(self.label.clone())
            .class("ui-collapsible-trigger")
            .class(if expanded { "expanded" } else { "collapsed" })
            .bind(&trigger)
            .node_id(trigger_id)
            .expanded(expanded)
            .controls(&body)
            .disabled(self.disabled)
            .semantics(Semantics {
                read_only: Some(read_only),
                ..Default::default()
            })
            .on_activate(move |activation| {
                if !read_only {
                    value.activate(activation, |before| !before);
                }
            })
            .child(
                Icon::glyph("chevron_right", IconSet::Outlined)
                    .size(16.0)
                    .view()
                    .class("ui-disclosure-indicator"),
            );
        let header: View = if let Some(level) = self.heading_level {
            ui_core::div()
                .class("ui-accordion-heading")
                .role(Role::HEADING)
                .semantics(Semantics {
                    heading_level: Some(level.into()),
                    ..Default::default()
                })
                .child(button)
                .into()
        } else {
            button.into()
        };
        ui_core::div()
            .column()
            .class("ui-collapsible")
            .unavailable(self.disabled)
            .child(header)
            .child(
                DisclosureContent {
                    root: RootAttributes::default(),
                    identity: Identity::default(),
                    inputs: ComponentInputs::default(),
                    expanded,
                    body,
                    trigger,
                    trigger_id,
                }
                .child(cx.children()),
            )
    }
}

#[derive(PartialEq, ui_core::Component)]
struct DisclosureContent {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children)]
    inputs: ComponentInputs,
    expanded: bool,
    body: ElementRef,
    trigger: ElementRef,
    trigger_id: Id,
}

impl Component for DisclosureContent {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        if !self.expanded && cx.focused_in_component() {
            cx.request_focus(self.trigger_id);
        }
        ui_core::div()
            .column()
            .class("ui-collapsible-content")
            .class(if self.expanded {
                "expanded"
            } else {
                "collapsed"
            })
            .bind(&self.body)
            .labelled_by([self.trigger.clone()])
            .unavailable(!self.expanded)
            .child(
                ui_core::div()
                    .column()
                    .class("ui-collapsible-body")
                    .child(cx.children()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use ui_core::view::{FocusScope, InitialFocus};
    use ui_core::{Event, Key};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    #[test]
    fn collapsing_focused_content_restores_its_trigger_before_the_next_activation() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let expanded = Signal::new(frame.signals(), Id::str("expanded"), || true);
        let content_action = ElementRef::new();
        let build = |frame: &mut TemplateFrame, time| {
            let close = expanded.clone();
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                ui_core::div()
                    .column()
                    .child(
                        FocusScope::new()
                            .initial_focus(InitialFocus::Target(content_action.clone()))
                            .child(
                                Collapsible::bound("Details", expanded.clone()).child(
                                    Button::new("Close from content")
                                        .bind(&content_action)
                                        .on_click(move || close.set(false)),
                                ),
                            ),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert!(
            !expanded.get(),
            "the content action owns focus and closes the panel"
        );
        frame.handle(&Event::KeyReleased { key: Key::Enter });
        build(&mut frame, 0.2);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert!(
            expanded.get(),
            "the unavailable content returns focus to its own trigger"
        );
    }
}
