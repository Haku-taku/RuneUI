//! Exclusive choices with one caller-owned selected key.

use ui_core::EventHandler;
use ui_core::input::event::Semantics;
use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::view::{Callback, Role};
use ui_core::{
    Component, Cx, ElementRef, Focusability, Id, Identity, Interactive, Key, Keyed, Modifiers,
    NodeElement, ParentElement, RootAttributes, Signal, Styled, View,
};

use super::{Activation, Icon, ValueBinding, ValueRequest, activate_action};

/// One radio choice for custom compositions. Use `RadioGroup` for group navigation.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Radio {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    label: String,
    checked: bool,
    disabled: bool,
    read_only: bool,
    segmented: bool,
    icon: Option<Icon>,
    icon_only: bool,
    #[ui(events)]
    request: EventHandler<ValueRequest<bool>>,
}

impl Radio {
    /// Propose `true` on activation; selecting an already checked radio is a no-op.
    pub fn controlled(
        label: impl Into<String>,
        checked: bool,
        request: impl Fn(ValueRequest<bool>) + 'static,
    ) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            label: label.into(),
            checked,
            disabled: false,
            read_only: false,
            segmented: false,
            icon: None,
            icon_only: false,
            request: EventHandler::new(request),
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Keep focus and navigation available while preventing selection changes.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
}

impl Component for Radio {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let checked = self.checked;
        let read_only = self.read_only;
        let request = self.request.clone();
        let mut root = activate_action(
            ui_core::div()
                .row()
                .cross_align(0.0)
                .cross_pos(0.5)
                .class("ui-radio")
                .role(Role::RADIO)
                .accessible_name(self.label.clone())
                .checked(checked)
                .unavailable(self.disabled)
                .focusability(Focusability::Sequential)
                .semantics(Semantics {
                    checked: Some(checked),
                    read_only: Some(read_only),
                    ..Default::default()
                }),
            true,
            false,
            "ui.radio.select",
            Callback::new(move |activation| {
                if !checked && !read_only {
                    request.emit(ValueRequest {
                        before: checked,
                        proposed: true,
                        activation,
                    });
                }
            }),
        );
        if self.segmented {
            root = root.class("ui-segment");
        } else {
            root = root.child(
                ui_core::div()
                    .class("ui-radio-indicator")
                    .child(ui_core::div().class("ui-radio-dot")),
            );
        }
        if let Some(icon) = self.icon {
            root = root.child(icon.view().class("ui-radio-icon"));
        }
        if self.icon_only {
            root.class("icon-only")
        } else {
            root.child(ui_core::text(self.label.clone()).class("ui-radio-label"))
        }
    }
}

/// A stable exclusive-choice value and its caller-localized label.
#[derive(Clone, Debug, PartialEq)]
pub struct RadioItem {
    id: Id,
    label: String,
    disabled: bool,
    icon: Option<Icon>,
    icon_only: bool,
}

impl RadioItem {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            disabled: false,
            icon: None,
            icon_only: false,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self.icon_only = false;
        self
    }

    /// Use the label as the accessible name while displaying only the icon.
    pub fn icon_only(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self.icon_only = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// An exclusive-choice group with one Tab stop and wrapping arrow navigation.
///
/// The owner alone writes the selected key. Removing or disabling that key does
/// not select another value; the first enabled item becomes the Tab entry.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct RadioGroup {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    name: String,
    #[ui(events)]
    value: ValueBinding<Option<Id>>,
    items: Vec<RadioItem>,
    disabled: bool,
    read_only: bool,
    segmented: bool,
}

impl RadioGroup {
    pub fn bound(
        name: impl Into<String>,
        selected: Signal<Option<Id>>,
        items: impl IntoIterator<Item = RadioItem>,
    ) -> Self {
        Self::with_binding(name.into(), ValueBinding::Bound(selected), items)
    }

    pub fn controlled(
        name: impl Into<String>,
        selected: Option<Id>,
        items: impl IntoIterator<Item = RadioItem>,
        request: impl Fn(ValueRequest<Option<Id>>) + 'static,
    ) -> Self {
        Self::with_binding(
            name.into(),
            ValueBinding::Controlled {
                value: selected,
                request: EventHandler::new(request),
            },
            items,
        )
    }

    fn with_binding(
        name: String,
        value: ValueBinding<Option<Id>>,
        items: impl IntoIterator<Item = RadioItem>,
    ) -> Self {
        let mut unique = Vec::new();
        for item in items {
            if unique
                .iter()
                .any(|previous: &RadioItem| previous.id == item.id)
            {
                log::warn!("RadioGroup ignores a duplicate item key: {:?}", item.id);
            } else {
                unique.push(item);
            }
        }
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            name,
            value,
            items: unique,
            disabled: false,
            read_only: false,
            segmented: false,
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

    pub(crate) fn segmented(mut self) -> Self {
        self.segmented = true;
        self
    }
}

impl Component for RadioGroup {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = self.value.get();
        let active = cx.use_signal(Id::str("ui-radio/active"), || None::<Id>);
        let focused = cx.focused_in_component();
        let eligible = |key: Id| {
            self.items
                .iter()
                .any(|item| item.id == key && !item.disabled)
        };
        let chosen = selected.filter(|key| eligible(*key)).or_else(|| {
            self.items
                .iter()
                .find(|item| !item.disabled)
                .map(|item| item.id)
        });
        let current = if focused {
            active.get().filter(|key| eligible(*key)).or(chosen)
        } else {
            chosen
        };
        if active.peek() != current {
            active.set(current);
        }
        let references: Vec<_> = self
            .items
            .iter()
            .map(|item| {
                let reference = cx
                    .use_signal(Id::of(("ui-radio/item", item.id)), ElementRef::new)
                    .get();
                (item.id, reference)
            })
            .collect();
        let value = self.value.clone();
        let read_only = self.read_only;
        let activation_state = active.clone();
        let mut root = activate_action(
            ui_core::div()
                .column()
                .class("ui-radio-group")
                .role(Role::RADIO_GROUP)
                .accessible_name(self.name.clone())
                .unavailable(self.disabled)
                .focusability(if current.is_some() {
                    Focusability::Sequential
                } else {
                    Focusability::None
                })
                .semantics(Semantics {
                    read_only: Some(read_only),
                    ..Default::default()
                }),
            true,
            false,
            "ui.radio-group.select",
            Callback::new(move |activation| {
                if !read_only && let Some(key) = activation_state.peek() {
                    propose(&value, key, activation);
                }
            }),
        );
        if self.segmented {
            root = root.row().class("ui-segmented");
        }
        if let Some((_, reference)) = references.iter().find(|(key, _)| Some(*key) == current) {
            root = root.active_descendant(reference);
        }
        for (key, command) in [
            (Key::Left, "ui.radio.previous"),
            (Key::Up, "ui.radio.previous"),
            (Key::Right, "ui.radio.next"),
            (Key::Down, "ui.radio.next"),
        ] {
            root = root.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
        }
        let targets: Vec<_> = self
            .items
            .iter()
            .filter(|item| !item.disabled)
            .map(|item| item.id)
            .collect();
        let keyboard_state = active.clone();
        let keyboard_value = self.value.clone();
        root = root.on(EventKind::Shortcut, move |event| {
            let forward = match event.shortcut {
                Some(ShortcutId("ui.radio.next")) => true,
                Some(ShortcutId("ui.radio.previous")) => false,
                _ => return,
            };
            event.stop();
            if let Some(key) = keyboard_state
                .peek()
                .and_then(|key| neighbor(&targets, key, forward))
            {
                keyboard_state.set(Some(key));
                if !read_only {
                    propose(
                        &keyboard_value,
                        key,
                        Activation {
                            origin: super::ActivationOrigin::Keyboard,
                            modifiers: event.modifiers,
                        },
                    );
                }
            }
        });
        for item in &self.items {
            let key = item.id;
            let value = self.value.clone();
            let pointer_state = active.clone();
            let Some((_, reference)) = references.iter().find(|(id, _)| *id == key) else {
                continue;
            };
            let mut radio =
                Radio::controlled(item.label.clone(), selected == Some(key), move |request| {
                    pointer_state.set(Some(key));
                    propose(&value, key, request.activation);
                });
            radio.segmented = self.segmented;
            radio.icon = item.icon;
            radio.icon_only = item.icon_only;
            root = root.child(
                radio
                    .key(key)
                    .bind(reference)
                    .disabled(item.disabled)
                    .read_only(read_only)
                    .focusability(Focusability::None)
                    .class(if focused && current == Some(key) && cx.focus_visible() {
                        "keyboard-active"
                    } else {
                        "keyboard-inactive"
                    })
                    .on(EventKind::Click, {
                        let active = active.clone();
                        move |_| active.set(Some(key))
                    }),
            );
        }
        root
    }
}

fn propose(value: &ValueBinding<Option<Id>>, key: Id, activation: Activation) {
    if value.get() != Some(key) {
        value.activate(activation, |_| Some(key));
    }
}

fn neighbor(targets: &[Id], current: Id, forward: bool) -> Option<Id> {
    let position = targets.iter().position(|key| *key == current)?;
    let next = if forward {
        (position + 1) % targets.len()
    } else if position == 0 {
        targets.len().checked_sub(1)?
    } else {
        position - 1
    };
    targets.get(next).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::Event;
    use ui_core::view::{FocusScope, InitialFocus};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    const FIRST: Id = Id::str("first");
    const MIDDLE: Id = Id::str("middle");
    const LAST: Id = Id::str("last");

    #[test]
    fn radio_group_arrows_skip_disabled_wrap_and_keep_selection_key_on_reorder() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let selected = Signal::new(frame.signals(), Id::str("selected"), || Some(FIRST));
        let items = Signal::new(frame.signals(), Id::str("items"), || {
            vec![
                RadioItem::new(FIRST, "First")
                    .icon_only(Icon::glyph("light_mode", super::super::IconSet::Outlined)),
                RadioItem::new(MIDDLE, "Middle").disabled(true),
                RadioItem::new(LAST, "Last"),
            ]
        });
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(
                        FocusScope::new()
                            .initial_focus(InitialFocus::First)
                            .child(RadioGroup::bound("Choices", selected.clone(), items.get())),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Down });
        assert_eq!(
            selected.get(),
            Some(LAST),
            "arrow selects the next enabled key"
        );
        build(&mut frame, 0.1);
        frame.handle(&Event::KeyPressed { key: Key::Right });
        assert_eq!(selected.get(), Some(FIRST), "arrows wrap");
        items.set(vec![
            RadioItem::new(LAST, "Last"),
            RadioItem::new(FIRST, "First"),
        ]);
        build(&mut frame, 0.2);
        assert_eq!(
            selected.get(),
            Some(FIRST),
            "reorder never changes the owner value"
        );
        frame.handle(&Event::KeyPressed { key: Key::Left });
        assert_eq!(selected.get(), Some(LAST), "navigation uses the new order");
        items.set(vec![RadioItem::new(FIRST, "First")]);
        build(&mut frame, 0.3);
        assert_eq!(
            selected.get(),
            Some(LAST),
            "removal does not silently choose a fallback value"
        );
    }

    #[test]
    fn radio_group_rejected_requests_keep_owner_value_and_read_only_blocks_all_writers() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let requests = Rc::new(RefCell::new(Vec::new()));
        let read_only = Signal::new(frame.signals(), Id::str("read-only"), || false);
        let exited = Rc::new(std::cell::Cell::new(0_u32));
        let returned = Rc::new(std::cell::Cell::new(0_u32));
        let build = |frame: &mut TemplateFrame, time| {
            let requests = requests.clone();
            let exited = exited.clone();
            let returned = returned.clone();
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(
                        super::super::Button::new("Previous control")
                            .on_click(move || returned.set(returned.get() + 1)),
                    )
                    .child(
                        FocusScope::new().initial_focus(InitialFocus::First).child(
                            RadioGroup::controlled(
                                "Choices",
                                Some(FIRST),
                                [RadioItem::new(FIRST, "First"), RadioItem::new(LAST, "Last")],
                                move |request| requests.borrow_mut().push(request),
                            )
                            .read_only(read_only.get()),
                        ),
                    )
                    .child(
                        super::super::Button::new("Next control")
                            .on_click(move || exited.set(exited.get() + 1)),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Space });
        frame.handle(&Event::KeyReleased { key: Key::Space });
        assert!(
            requests.borrow().is_empty(),
            "checked radio is not a toggle"
        );
        frame.handle(&Event::KeyPressed { key: Key::Down });
        build(&mut frame, 0.1);
        frame.handle(&Event::KeyPressed { key: Key::Space });
        frame.handle(&Event::KeyReleased { key: Key::Space });
        assert_eq!(
            requests.borrow().len(),
            2,
            "arrow and Space both propose without local acceptance"
        );
        for request in requests.borrow().iter() {
            assert_eq!(
                (request.before, request.proposed),
                (Some(FIRST), Some(LAST))
            );
        }
        requests.borrow_mut().clear();
        read_only.set(true);
        build(&mut frame, 0.2);
        for key in [Key::Up, Key::Down, Key::Space] {
            frame.handle(&Event::KeyPressed { key });
            frame.handle(&Event::KeyReleased { key });
        }
        assert!(
            requests.borrow().is_empty(),
            "read-only applies to navigation and activation"
        );
        frame.handle(&Event::Modifiers(Modifiers {
            shift: true,
            ..Modifiers::NONE
        }));
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::Modifiers(Modifiers::NONE));
        build(&mut frame, 0.3);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            returned.get(),
            1,
            "Shift+Tab exits rather than visiting the checked radio again"
        );
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Down });
        build(&mut frame, 0.4);
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        build(&mut frame, 0.5);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            exited.get(),
            1,
            "Tab exits the group even when focus differs from the rejected owner value"
        );
    }
}
