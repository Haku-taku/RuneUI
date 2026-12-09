//! A horizontal tab strip under the retained view protocol.

use ui_core::EventHandler;
use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::ShortcutId;
use ui_core::view::{Callback, Role};
use ui_core::{
    Component, Cx, ElementRef, Focusability, Id, Identity, Interactive, Key, KeyChord, Keyed,
    Modifiers, NodeElement, ParentElement, RootAttributes, Signal, Styled, View,
};

use super::{Icon, activate};

/// One destination in a [`Tabs`] strip.
#[derive(Clone, Debug, PartialEq)]
pub struct TabItem {
    id: Id,
    label: String,
    icon: Option<Icon>,
    disabled: bool,
}

impl TabItem {
    /// A selectable tab whose value is `id`.
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            icon: None,
            disabled: false,
        }
    }

    /// Draw a leading icon inside the tab.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Keep the tab visible but inert.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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

/// A tab strip over caller-owned destinations.
///
/// The selected destination is an [`Id`], not a position, so reordering or
/// inserting tabs does not silently retarget the application. Clicking a tab
/// writes `selected` and then emits the optional callback; a disabled tab paints
/// normally but never receives input. The strip owns structure, roles and the
/// `ui-tabs`, `ui-tab`, `label` and `indicator` class contract. Appearance,
/// including the selected underline, stays in the stylesheet.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Tabs {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    selected: Signal<Id>,
    items: Vec<TabItem>,
    #[ui(events)]
    on_select: Option<EventHandler<Id>>,
}

impl Tabs {
    pub fn new(selected: Signal<Id>, items: impl IntoIterator<Item = TabItem>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            selected,
            items: items.into_iter().collect(),
            on_select: None,
        }
    }

    /// Hear a destination after the selected signal has moved.
    pub fn on_select(mut self, action: impl Fn(Id) + 'static) -> Self {
        self.on_select = Some(EventHandler::new(action));
        self
    }
}

impl Component for Tabs {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = self.selected.get();
        let focused = cx.focused_in_component();
        let active = cx.use_signal(Id::str("ui-tabs/active"), || None::<Id>);
        let eligible = |id: Id| {
            self.items
                .iter()
                .any(|item| item.id == id && !item.disabled)
        };
        let chosen = Some(selected).filter(|id| eligible(*id)).or_else(|| {
            self.items
                .iter()
                .find(|item| !item.disabled)
                .map(|item| item.id)
        });
        let current = if focused {
            active.get().filter(|id| eligible(*id)).or(chosen)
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
                    .use_signal(Id::of(("ui-tabs/item", item.id)), ElementRef::new)
                    .get();
                (item.id, reference)
            })
            .collect();
        let mut root = ui_core::div()
            .row()
            .cross_align(0.0)
            .cross_pos(0.5)
            .class("ui-tabs")
            .role(Role::TAB_LIST)
            .focusability(Focusability::None);

        for item in &self.items {
            let is_active = current == Some(item.id);
            let mut tab = ui_core::div()
                .row()
                .cross_align(0.0)
                .cross_pos(0.5)
                .class("ui-tab")
                .role(Role::TAB)
                .key(item.id)
                .accessible_name(item.label.clone())
                .selected(item.id == selected)
                .disabled(item.disabled)
                .focusability(if item.disabled {
                    Focusability::None
                } else if is_active {
                    Focusability::Sequential
                } else {
                    Focusability::Programmatic
                });

            if !item.disabled {
                let signal = self.selected.clone();
                let on_select = self.on_select.clone();
                let active_state = active.clone();
                let id = item.id;
                tab = activate(
                    tab,
                    TABS_ACTIVATE,
                    Callback::new(move |()| {
                        active_state.set(Some(id));
                        if signal.peek() != id {
                            signal.set(id);
                            if let Some(on_select) = &on_select {
                                on_select.emit(id);
                            }
                        }
                    }),
                );
            }

            if let Some((_, reference)) = references.iter().find(|(id, _)| *id == item.id) {
                tab = tab.bind(reference);
            }
            if let Some(icon) = item.icon {
                tab = tab.child(icon.view());
            }
            tab = tab
                .child(ui_core::text(item.label.clone()).class("label"))
                .child(ui_core::div().class("indicator"));
            root = root.child(tab);
        }

        for (key, command) in [
            (Key::Left, "ui.tabs.previous"),
            (Key::Right, "ui.tabs.next"),
            (Key::Home, "ui.tabs.first"),
            (Key::End, "ui.tabs.last"),
        ] {
            root = root.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
        }
        let keyboard_active = active.clone();
        let targets: Vec<_> = self
            .items
            .iter()
            .filter(|item| !item.disabled)
            .map(|item| item.id)
            .collect();
        let references = references.clone();
        root = root.on(EventKind::Shortcut, move |event| {
            let current = keyboard_active.peek().filter(|id| targets.contains(id));
            let next = match event.shortcut {
                Some(ShortcutId("ui.tabs.first")) => targets.first().copied(),
                Some(ShortcutId("ui.tabs.last")) => targets.last().copied(),
                Some(ShortcutId("ui.tabs.next")) => neighbor(&targets, current, true),
                Some(ShortcutId("ui.tabs.previous")) => neighbor(&targets, current, false),
                _ => return,
            };
            let Some(next) = next else {
                return;
            };
            event.stop();
            keyboard_active.set(Some(next));
            if let Some((_, reference)) = references.iter().find(|(id, _)| *id == next) {
                event.focus(reference);
            }
        });
        root
    }
}

/// The binding id a tab reports for Space/Enter activation.
const TABS_ACTIVATE: &str = "ui.tabs.activate";

fn neighbor(targets: &[Id], current: Option<Id>, forward: bool) -> Option<Id> {
    let position = current.and_then(|id| targets.iter().position(|key| *key == id));
    match (position, forward) {
        (Some(position), true) => targets
            .get(position + 1)
            .or_else(|| targets.first())
            .copied(),
        (Some(0), false) => targets.last().copied(),
        (Some(position), false) => targets.get(position - 1).copied(),
        (None, true) => targets.first().copied(),
        (None, false) => targets.last().copied(),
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
    const MIDDLE: Id = Id::str("middle");
    const LAST: Id = Id::str("last");

    fn lane(
        selected: Signal<Id>,
        items: Vec<TabItem>,
        before: Rc<std::cell::Cell<u32>>,
        after: Rc<std::cell::Cell<u32>>,
    ) -> impl FnMut(&mut TemplateFrame, f64) {
        move |frame: &mut TemplateFrame, time| {
            let selected = selected.clone();
            let items = items.clone();
            let before = before.clone();
            let after = after.clone();
            frame.build((400, 200), 1.0, time, 0.0, None, move |_| {
                View::column()
                    .child(super::super::Button::new("Before").on_click(move || {
                        before.set(before.get() + 1);
                    }))
                    .child(Tabs::new(selected, items))
                    .child(super::super::Button::new("After").on_click(move || {
                        after.set(after.get() + 1);
                    }))
                    .into()
            });
        }
    }

    #[test]
    fn tab_list_is_one_stop_and_arrows_move_focus_without_selecting() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let selected = Signal::new(frame.signals(), Id::str("selected"), || SECOND);
        let before = Rc::new(std::cell::Cell::new(0));
        let after = Rc::new(std::cell::Cell::new(0));
        let mut build = lane(
            selected.clone(),
            vec![TabItem::new(FIRST, "First"), TabItem::new(SECOND, "Second")],
            before.clone(),
            after.clone(),
        );
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected.get(), SECOND, "the selected tab is the only stop");

        frame.handle(&Event::KeyPressed { key: Key::Right });
        build(&mut frame, 0.1);
        assert_eq!(selected.get(), SECOND, "arrows do not select");
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            selected.get(),
            FIRST,
            "Right moved focus to the first tab and Enter selected it"
        );
        build(&mut frame, 0.2);

        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(after.get(), 1, "Tab left the strip for the next button");
        assert_eq!(selected.get(), FIRST, "the second tab was not another stop");
    }

    #[test]
    fn tab_list_skips_disabled_tabs_and_home_end_reach_the_edges() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let selected = Signal::new(frame.signals(), Id::str("selected"), || FIRST);
        let before = Rc::new(std::cell::Cell::new(0));
        let after = Rc::new(std::cell::Cell::new(0));
        let mut build = lane(
            selected.clone(),
            vec![
                TabItem::new(FIRST, "First"),
                TabItem::new(MIDDLE, "Middle").disabled(true),
                TabItem::new(LAST, "Last"),
            ],
            before,
            after,
        );
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Tab });

        frame.handle(&Event::KeyPressed { key: Key::Right });
        build(&mut frame, 0.1);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected.get(), LAST, "disabled tabs are skipped");
        build(&mut frame, 0.2);

        frame.handle(&Event::KeyPressed { key: Key::Home });
        build(&mut frame, 0.3);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected.get(), FIRST);
        build(&mut frame, 0.4);

        frame.handle(&Event::KeyPressed { key: Key::End });
        build(&mut frame, 0.5);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected.get(), LAST);
        build(&mut frame, 0.6);

        frame.handle(&Event::KeyPressed { key: Key::Right });
        build(&mut frame, 0.7);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            selected.get(),
            FIRST,
            "Right wraps after the last enabled tab"
        );
    }

    #[test]
    fn tab_list_reenters_at_the_selected_tab_after_focus_leaves() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let selected = Signal::new(frame.signals(), Id::str("selected"), || SECOND);
        let before = Rc::new(std::cell::Cell::new(0));
        let after = Rc::new(std::cell::Cell::new(0));
        let mut build = lane(
            selected.clone(),
            vec![TabItem::new(FIRST, "First"), TabItem::new(SECOND, "Second")],
            before,
            after.clone(),
        );
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Right });
        build(&mut frame, 0.1);

        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(after.get(), 1, "focus left the strip");
        assert_eq!(selected.get(), SECOND, "leaving does not select");
        build(&mut frame, 0.2);

        frame.handle(&Event::Modifiers(Modifiers {
            shift: true,
            ..Modifiers::NONE
        }));
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::Modifiers(Modifiers::NONE));
        build(&mut frame, 0.3);
        frame.handle(&Event::KeyPressed { key: Key::Right });
        build(&mut frame, 0.4);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            selected.get(),
            FIRST,
            "re-entry uses the selected tab, not the last focused tab"
        );
    }
}
