//! A single-stop toolbar over caller-declared actions.

use std::rc::Rc;

use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::ShortcutId;
use ui_core::view::Role;
use ui_core::{
    Component, Cx, ElementRef, Focusability, Id, Identity, Interactive, Key, KeyChord, Keyed,
    Modifiers, NodeElement, ParentElement, RootAttributes, Styled, View,
};

use super::Icon;

/// One action in a [`Toolbar`].
#[derive(Clone)]
pub struct ToolbarItem {
    id: Id,
    label: String,
    icon: Option<Icon>,
    disabled: bool,
    action: Option<Rc<dyn Fn()>>,
}

impl PartialEq for ToolbarItem {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.label == other.label
            && self.icon == other.icon
            && self.disabled == other.disabled
            && match (&self.action, &other.action) {
                (None, None) => true,
                (Some(left), Some(right)) => Rc::ptr_eq(left, right),
                _ => false,
            }
    }
}

impl ToolbarItem {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            icon: None,
            disabled: false,
            action: None,
        }
    }

    /// Draw a leading icon inside the item.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Keep the item visible but inert.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Run this action when the item is activated.
    pub fn on_click(mut self, action: impl Fn() + 'static) -> Self {
        self.action = Some(Rc::new(action));
        self
    }

    pub const fn id(&self) -> Id {
        self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }
}

/// A horizontal toolbar that is one tab stop.
///
/// The container holds focus and names the active item through
/// `active_descendant`. Tab enters at the first enabled item or the item last
/// active; Left and Right move the active item; Home and End reach the edges;
/// Enter or Space runs the active item's action. Items do not wrap. Appearance
/// stays in the stylesheet through `ui-toolbar` and `ui-toolbar-item`.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Toolbar {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    items: Vec<ToolbarItem>,
}

impl Toolbar {
    pub fn new(items: impl IntoIterator<Item = ToolbarItem>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            items: items.into_iter().collect(),
        }
    }
}

impl Component for Toolbar {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let focused = cx.focused_in_component();
        let active = cx.use_signal(Id::str("ui-toolbar/active"), || None::<Id>);
        let eligible = |id: Id| {
            self.items
                .iter()
                .any(|item| item.id == id && !item.disabled)
        };
        let first = self
            .items
            .iter()
            .find(|item| !item.disabled)
            .map(|item| item.id);
        let current = active.get().filter(|id| eligible(*id)).or(first);
        if active.peek() != current {
            active.set(current);
        }
        let references: Vec<_> = self
            .items
            .iter()
            .map(|item| {
                let reference = cx
                    .use_signal(Id::of(("ui-toolbar/item", item.id)), ElementRef::new)
                    .get();
                (item.id, reference)
            })
            .collect();
        let mut root = ui_core::div()
            .row()
            .cross_align(0.0)
            .cross_pos(0.5)
            .class("ui-toolbar")
            .role(Role::TOOLBAR)
            .focusability(if current.is_some() {
                Focusability::Sequential
            } else {
                Focusability::None
            })
            .shortcut(
                KeyChord::new(Key::Enter, Modifiers::NONE),
                ShortcutId(TOOLBAR_ACTIVATE),
            )
            .shortcut(
                KeyChord::new(Key::Space, Modifiers::NONE),
                ShortcutId(TOOLBAR_ACTIVATE),
            );
        if let Some((_, reference)) = references.iter().find(|(id, _)| Some(*id) == current) {
            root = root.active_descendant(reference);
        }

        for item in &self.items {
            let active_item = current == Some(item.id);
            let mut button = ui_core::div()
                .row()
                .cross_align(0.0)
                .cross_pos(0.5)
                .class("ui-toolbar-item")
                .class(if active_item {
                    "active-item"
                } else {
                    "inactive-item"
                })
                .class(if focused && active_item && cx.focus_visible() {
                    "keyboard-active"
                } else {
                    "pointer-active"
                })
                .role(Role::BUTTON)
                .key(item.id)
                .accessible_name(item.label.clone())
                .disabled(item.disabled)
                .focusability(Focusability::None);
            if let Some(action) = &item.action
                && !item.disabled
            {
                let action = action.clone();
                let clicked_active = active.clone();
                let id = item.id;
                button = button.on(EventKind::Click, move |_| {
                    clicked_active.set(Some(id));
                    action();
                });
            }
            if let Some((_, reference)) = references.iter().find(|(id, _)| *id == item.id) {
                button = button.bind(reference);
            }
            if let Some(icon) = item.icon {
                button = button.child(icon.view());
            }
            button = button.child(ui_core::text(item.label.clone()).class("label"));
            root = root.child(button);
        }

        for (key, command) in [
            (Key::Left, "ui.toolbar.previous"),
            (Key::Right, "ui.toolbar.next"),
            (Key::Home, "ui.toolbar.first"),
            (Key::End, "ui.toolbar.last"),
        ] {
            root = root.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
        }
        let keyboard_active = active.clone();
        let actions: Vec<Option<Rc<dyn Fn()>>> =
            self.items.iter().map(|item| item.action.clone()).collect();
        let ids: Vec<Id> = self.items.iter().map(|item| item.id).collect();
        let targets: Vec<_> = self
            .items
            .iter()
            .filter(|item| !item.disabled)
            .map(|item| item.id)
            .collect();
        root = root.on(EventKind::Shortcut, move |event| {
            if event.shortcut == Some(ShortcutId(TOOLBAR_ACTIVATE)) {
                event.stop();
                let Some(current) = keyboard_active.peek() else {
                    return;
                };
                let Some(index) = ids.iter().position(|id| *id == current) else {
                    return;
                };
                if let Some(action) = actions.get(index).and_then(Option::as_ref) {
                    action();
                }
                return;
            }
            let current = keyboard_active.peek().filter(|id| targets.contains(id));
            let next = match event.shortcut {
                Some(ShortcutId("ui.toolbar.first")) => targets.first().copied(),
                Some(ShortcutId("ui.toolbar.last")) => targets.last().copied(),
                Some(ShortcutId("ui.toolbar.next")) => neighbor(&targets, current, true),
                Some(ShortcutId("ui.toolbar.previous")) => neighbor(&targets, current, false),
                _ => return,
            };
            let Some(next) = next else {
                return;
            };
            event.stop();
            keyboard_active.set(Some(next));
        });
        root
    }
}

const TOOLBAR_ACTIVATE: &str = "ui.toolbar.activate";

fn neighbor(targets: &[Id], current: Option<Id>, forward: bool) -> Option<Id> {
    let position = current.and_then(|id| targets.iter().position(|key| *key == id));
    match (position, forward) {
        (Some(position), true) => targets.get(position + 1).copied(),
        (Some(0), false) | (None, false) => None,
        (Some(position), false) => targets.get(position - 1).copied(),
        (None, true) => targets.first().copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::Event;
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    const FIRST: Id = Id::str("first");
    const SECOND: Id = Id::str("second");

    #[test]
    fn a_toolbar_is_one_stop_and_arrows_move_between_items() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let hits = Rc::new(std::cell::Cell::new(0));
        let before = Rc::new(std::cell::Cell::new(0));
        let after = Rc::new(std::cell::Cell::new(0));
        let build = {
            let hits = hits.clone();
            let before = before.clone();
            let after = after.clone();
            move |frame: &mut TemplateFrame, time| {
                let first = hits.clone();
                let second = hits.clone();
                let before = before.clone();
                let after = after.clone();
                frame.build((400, 200), 1.0, time, 0.0, None, move |_| {
                    View::column()
                        .child(super::super::Button::new("Before").on_click(move || {
                            before.set(before.get() + 1);
                        }))
                        .child(Toolbar::new([
                            ToolbarItem::new(FIRST, "First")
                                .on_click(move || first.set(first.get() + 1)),
                            ToolbarItem::new(SECOND, "Second")
                                .on_click(move || second.set(second.get() + 10)),
                        ]))
                        .child(super::super::Button::new("After").on_click(move || {
                            after.set(after.get() + 1);
                        }))
                        .into()
                });
            }
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(before.get(), 1, "the first Tab reaches the control before");
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(hits.get(), 1, "the first item is the entry target");

        frame.handle(&Event::KeyPressed { key: Key::Right });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(hits.get(), 11, "Right moved the active item");

        frame.handle(&Event::KeyPressed { key: Key::End });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(hits.get(), 21, "End stays on the last item");

        frame.handle(&Event::KeyPressed { key: Key::Home });
        frame.handle(&Event::KeyPressed { key: Key::Left });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(hits.get(), 22, "Left at the first item does not wrap");

        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            after.get(),
            1,
            "Tab leaves the toolbar for the next control"
        );
    }
}
