//! A two-state switch under the retained view protocol.

use ui_core::input::handlers::EventKind;
use ui_core::view::{Callback, Role};
use ui_core::{
    Component, Cx, Focusability, Identity, Interactive, NodeElement, ParentElement, RootAttributes,
    Sense, Signal, View,
};
use ui_css::InlineStyle;
use ui_platform::CssViewExt;

use super::{activate_action, custom_property};

/// One switch: a caller-owned boolean, a track and a thumb.
///
/// The control owns activation, keyboard support and the drag gesture. It emits
/// the part classes `track`, `halo` and `thumb` under its own root, so a
/// stylesheet can paint whichever appearance it names — MD3, Fluent or Glass.
/// Colour, size and motion are not decided here.
///
/// The thumb follows the pointer while held by writing `--switch-drag-x` (in
/// pixels) and adding the `dragging` class, which lets a stylesheet switch the
/// thumb to the pointer without the rest-state transition. A stylesheet that
/// ignores both simply sees the checked state instead.
#[derive(PartialEq, ui_core::Component)]
pub struct Switch {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    checked: Signal<bool>,
    disabled: bool,
}

impl Switch {
    /// A switch over `checked`; the caller keeps the value and hears the change
    /// through the same signal.
    pub fn new(checked: Signal<bool>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            checked,
            disabled: false,
        }
    }

    /// An inert switch: the engine removes it from focus and drops its input,
    /// while the track still paints its value.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for Switch {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let drag = cx.use_signal(ui_core::Id::str("drag"), InlineStyle::default);
        let checked = self.checked.clone();
        let mut root = activate_action(
            ui_core::div()
                .class("ui-switch")
                .role(Role::SWITCH)
                .checked_signal(self.checked.clone())
                .sense(Sense::CLICK | Sense::DRAG | Sense::FOCUSABLE)
                .focusability(Focusability::Sequential)
                .disabled(self.disabled)
                .child(ui_core::div().class("track"))
                .child(ui_core::div().class("halo").css_signal(drag.clone()))
                .child(ui_core::div().class("thumb").css_signal(drag.clone())),
            true,
            true,
            "ui.switch.toggle",
            Callback::new(move |_| checked.update(|value| *value = !*value)),
        );
        if !drag.get().declarations().is_empty() {
            root = root.class("dragging");
        }
        let position = drag.clone();
        root = root.on(
            EventKind::DragStarted | EventKind::DragMoved,
            move |event| {
                if let Some(local) = event.local {
                    position.set(InlineStyle::new(vec![custom_property(
                        "--switch-drag-x",
                        &format!("{}px", local.x),
                    )]));
                }
            },
        );
        let checked = self.checked.clone();
        let position = drag.clone();
        root = root.on(EventKind::DragDropped, move |event| {
            set_from_pointer(&checked, event);
            position.set(InlineStyle::default());
        });
        root = root.on(EventKind::DragCancelled, move |_| {
            drag.set(InlineStyle::default())
        });
        root
    }
}

fn set_from_pointer(checked: &Signal<bool>, event: &ui_core::EventCtx<'_>) {
    if let (Some(local), Some(size)) = (event.local, event.size)
        && size.w > 0.0
    {
        let next = local.x >= size.w * 0.5;
        if checked.peek() != next {
            checked.set(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Switch;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::view::{FocusScope, InitialFocus};
    use ui_core::{Event, Id, Key, ParentElement, Signal, View};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    #[test]
    fn holding_space_toggles_a_switch_once() {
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
        let checked = Signal::new(frame.signals(), Id::str("checked"), || false);
        frame.build((200, 100), 1.0, 0.0, 0.0, None, |_| {
            View::column()
                .child(
                    FocusScope::new()
                        .initial_focus(InitialFocus::First)
                        .child(Switch::new(checked.clone())),
                )
                .into()
        });
        frame.handle(&Event::KeyPressed { key: Key::Space });
        assert!(!checked.get(), "Space activates on release");
        frame.handle(&Event::KeyReleased { key: Key::Space });
        assert!(checked.get(), "Space toggles the switch");
        frame.handle(&Event::KeyPressed { key: Key::Space });
        frame.handle(&Event::KeyRepeated { key: Key::Space });
        assert!(
            checked.get(),
            "holding Space must not toggle the switch again"
        );
        frame.handle(&Event::KeyReleased { key: Key::Space });
        assert!(!checked.get(), "the held sequence toggles exactly once");
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert!(checked.get(), "Enter remains an optional activation key");
    }
}
