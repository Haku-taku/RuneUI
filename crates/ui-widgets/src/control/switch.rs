//! A two-state switch under the retained view protocol.

use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::view::Role;
use ui_core::{
    Component, Cx, Identity, Interactive, Key, Modifiers, NodeElement, ParentElement,
    RootAttributes, Sense, Signal, View,
};
use ui_css::InlineStyle;
use ui_platform::CssViewExt;

use super::custom_property;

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
        let mut root = ui_core::div()
            .class("ui-switch")
            .role(Role::SWITCH)
            .checked_signal(self.checked.clone())
            .sense(Sense::CLICK | Sense::DRAG | Sense::FOCUSABLE)
            .disabled(self.disabled)
            .shortcut(
                KeyChord::new(Key::Space, Modifiers::NONE),
                ShortcutId("toggle"),
            )
            .shortcut(
                KeyChord::new(Key::Enter, Modifiers::NONE),
                ShortcutId("toggle"),
            )
            .child(ui_core::div().class("track"))
            .child(ui_core::div().class("halo").css_signal(drag.clone()))
            .child(ui_core::div().class("thumb").css_signal(drag.clone()));
        if !drag.get().declarations().is_empty() {
            root = root.class("dragging");
        }
        let checked = self.checked.clone();
        root = root.on(EventKind::Click, move |_| {
            checked.update(|value| *value = !*value)
        });
        let checked = self.checked.clone();
        root = root.on(EventKind::Shortcut, move |_| {
            checked.update(|value| *value = !*value)
        });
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
