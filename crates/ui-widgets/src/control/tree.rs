//! A hierarchical tree with one active item, expand/collapse, and typeahead.

use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::ShortcutId;
use ui_core::layout::{Len, LenInsets};
use ui_core::view::Role;
use ui_core::{
    Component, Cx, ElementRef, EventHandler, Focusability, Id, Identity, Interactive, Key,
    KeyChord, Keyed, Modifiers, NodeElement, ParentElement, RootAttributes, Signal, Styled, View,
};

/// One node in a [`Tree`].
#[derive(Clone, Debug, PartialEq)]
pub struct TreeItem {
    id: Id,
    label: String,
    children: Vec<TreeItem>,
    disabled: bool,
}

impl TreeItem {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            children: Vec::new(),
            disabled: false,
        }
    }

    /// Add one child node.
    pub fn child(mut self, child: TreeItem) -> Self {
        self.children.push(child);
        self
    }

    /// Add several child nodes in order.
    pub fn children(mut self, children: impl IntoIterator<Item = TreeItem>) -> Self {
        self.children.extend(children);
        self
    }

    /// Keep the node visible but inert.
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

    pub fn child_items(&self) -> &[TreeItem] {
        &self.children
    }

    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }
}

/// A hierarchical tree that is one tab stop.
///
/// The container holds focus and names the active item through
/// `active_descendant`. Up and Down walk the visible order; Right expands a
/// collapsed parent or enters its first child; Left collapses an expanded
/// parent or returns to the parent; Home and End reach the edges; typing a
/// label prefix moves the active item without selecting it; Enter and Space
/// select the active item. Disabled nodes are skipped by keyboard navigation.
///
/// Structure and semantics come from `ui-tree` and `ui-tree-item`; appearance
/// and the expanded indicator stay in the stylesheet.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Tree {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    selected: Signal<Id>,
    items: Vec<TreeItem>,
    initially_expanded: Vec<Id>,
    #[ui(events)]
    on_select: Option<EventHandler<Id>>,
}

impl Tree {
    pub fn new(selected: Signal<Id>, items: impl IntoIterator<Item = TreeItem>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            selected,
            items: items.into_iter().collect(),
            initially_expanded: Vec::new(),
            on_select: None,
        }
    }

    /// Start with these parents open.
    pub fn expanded(mut self, ids: impl IntoIterator<Item = Id>) -> Self {
        self.initially_expanded = ids.into_iter().collect();
        self
    }

    /// Hear a selected item after the selected signal has moved.
    pub fn on_select(mut self, action: impl Fn(Id) + 'static) -> Self {
        self.on_select = Some(EventHandler::new(action));
        self
    }
}

#[derive(Clone, PartialEq, Default)]
struct TreeNavigation {
    active: Option<Id>,
    query: String,
    query_time: Option<f64>,
}

impl TreeNavigation {
    fn search(&mut self, entries: &[(Id, String, bool)], text: &str, now: f64) {
        if text.is_empty() || text.chars().any(char::is_control) || !now.is_finite() {
            return;
        }
        if self
            .query_time
            .is_none_or(|previous| now < previous || now - previous > 1.0)
        {
            self.query.clear();
        }
        self.query_time = Some(now);
        self.query.extend(text.chars().flat_map(char::to_lowercase));
        if self.query.len() > 256 {
            self.query.clear();
            return;
        }
        let mut characters = self.query.chars();
        let first = characters.next();
        let repeated = first.is_some() && characters.all(|character| Some(character) == first);
        let prefix = if repeated {
            first.map(String::from).unwrap_or_default()
        } else {
            self.query.clone()
        };
        let current = self
            .active
            .and_then(|id| entries.iter().position(|(entry, _, _)| *entry == id));
        let start = if repeated {
            current.map_or(0, |index| index + 1)
        } else {
            current.unwrap_or(0)
        };
        if let Some((id, _, _)) = (start..entries.len())
            .chain(0..start.min(entries.len()))
            .map(|index| &entries[index])
            .find(|(_, label, disabled)| !disabled && label.to_lowercase().starts_with(&prefix))
        {
            self.active = Some(*id);
        }
    }
}

struct Visible<'a> {
    item: &'a TreeItem,
    depth: usize,
    parent: Option<Id>,
}

fn flatten<'a>(
    items: &'a [TreeItem],
    expanded: &[Id],
    depth: usize,
    parent: Option<Id>,
    out: &mut Vec<Visible<'a>>,
) {
    for item in items {
        out.push(Visible {
            item,
            depth,
            parent,
        });
        if expanded.contains(&item.id) {
            flatten(&item.children, expanded, depth + 1, Some(item.id), out);
        }
    }
}

impl Component for Tree {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = self.selected.get();
        let expanded = cx.use_signal(Id::str("ui-tree/expanded"), || {
            self.initially_expanded.clone()
        });
        let navigation = cx.use_signal(Id::str("ui-tree/navigation"), TreeNavigation::default);
        let focused = cx.focused_in_component();
        let expanded_ids = expanded.get();
        let mut visible = Vec::new();
        flatten(&self.items, &expanded_ids, 0, None, &mut visible);
        let eligible: Vec<Id> = visible
            .iter()
            .filter(|entry| !entry.item.disabled)
            .map(|entry| entry.item.id)
            .collect();
        let chosen = Some(selected)
            .filter(|id| eligible.contains(id))
            .or_else(|| eligible.first().copied());
        let current = if focused {
            navigation
                .get()
                .active
                .filter(|id| eligible.contains(id))
                .or(chosen)
        } else {
            chosen
        };
        let mut state = navigation.peek();
        if state.active != current {
            state.active = current;
            navigation.set(state);
        }
        let references: Vec<_> = visible
            .iter()
            .map(|entry| {
                let reference = cx
                    .use_signal(Id::of(("ui-tree/item", entry.item.id)), ElementRef::new)
                    .get();
                (entry.item.id, reference)
            })
            .collect();
        let mut root = ui_core::div()
            .column()
            .class("ui-tree")
            .role(Role::TREE)
            .focusability(if eligible.is_empty() {
                Focusability::None
            } else {
                Focusability::Sequential
            });
        if let Some((_, reference)) = references.iter().find(|(id, _)| Some(*id) == current) {
            root = root.active_descendant(reference);
        }

        for entry in &visible {
            let item = entry.item;
            let open = expanded_ids.contains(&item.id);
            let indent = LenInsets {
                left: Len::Px(entry.depth as f32 * 16.0),
                ..LenInsets::ZERO
            };
            let mut row = ui_core::div()
                .row()
                .cross_align(0.0)
                .cross_pos(0.5)
                .class("ui-tree-item")
                .role(Role::TREE_ITEM)
                .key(item.id)
                .accessible_name(item.label.clone())
                .selected(item.id == selected)
                .expanded(open)
                .disabled(item.disabled)
                .focusability(Focusability::None)
                .padding(indent);
            if let Some((_, reference)) = references.iter().find(|(id, _)| *id == item.id) {
                row = row.bind(reference);
            }
            if !item.children.is_empty() {
                row = row.child(ui_core::text(if open { "▾" } else { "▸" }).class("indicator"));
            }
            row = row.child(ui_core::text(item.label.clone()).class("label"));
            root = root.child(row);
        }

        for (key, command) in [
            (Key::Up, "ui.tree.previous"),
            (Key::Down, "ui.tree.next"),
            (Key::Right, "ui.tree.expand"),
            (Key::Left, "ui.tree.collapse"),
            (Key::Home, "ui.tree.first"),
            (Key::End, "ui.tree.last"),
            (Key::Enter, "ui.tree.activate"),
            (Key::Space, "ui.tree.activate"),
        ] {
            root = root.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
        }
        let keyboard_navigation = navigation.clone();
        let keyboard_expanded = expanded.clone();
        let keyboard_selected = self.selected.clone();
        let on_select = self.on_select.clone();
        let items = self.items.clone();
        root = root.on(EventKind::Shortcut | EventKind::Text, move |event| {
            let mut state = keyboard_navigation.peek();
            let expanded_ids = keyboard_expanded.peek();
            let mut visible = Vec::new();
            flatten(&items, &expanded_ids, 0, None, &mut visible);
            let eligible: Vec<Id> = visible
                .iter()
                .filter(|entry| !entry.item.disabled)
                .map(|entry| entry.item.id)
                .collect();
            let current = state.active.filter(|id| eligible.contains(id));
            let position = current.and_then(|id| eligible.iter().position(|entry| *entry == id));
            match (event.shortcut, event.event) {
                (Some(ShortcutId("ui.tree.next")), _) => {
                    state.active = position
                        .and_then(|index| eligible.get(index + 1))
                        .copied()
                        .or(current);
                }
                (Some(ShortcutId("ui.tree.previous")), _) => {
                    state.active = position
                        .and_then(|index| index.checked_sub(1))
                        .and_then(|index| eligible.get(index))
                        .copied()
                        .or(current);
                }
                (Some(ShortcutId("ui.tree.first")), _) => {
                    state.active = eligible.first().copied();
                }
                (Some(ShortcutId("ui.tree.last")), _) => {
                    state.active = eligible.last().copied();
                }
                (Some(ShortcutId("ui.tree.expand")), _) => {
                    let Some(id) = current else { return };
                    let entry = visible.iter().find(|entry| entry.item.id == id);
                    let Some(entry) = entry else { return };
                    if entry.item.children.is_empty() {
                        return;
                    }
                    if expanded_ids.contains(&id) {
                        state.active = position
                            .and_then(|index| eligible.get(index + 1))
                            .copied()
                            .or(current);
                    } else {
                        let mut open = expanded_ids;
                        open.push(id);
                        keyboard_expanded.set(open);
                    }
                }
                (Some(ShortcutId("ui.tree.collapse")), _) => {
                    let Some(id) = current else { return };
                    if expanded_ids.contains(&id) {
                        keyboard_expanded.set(
                            expanded_ids
                                .into_iter()
                                .filter(|entry| *entry != id)
                                .collect(),
                        );
                    } else {
                        state.active = visible
                            .iter()
                            .find(|entry| entry.item.id == id)
                            .and_then(|entry| entry.parent)
                            .filter(|parent| eligible.contains(parent))
                            .or(current);
                    }
                }
                (Some(ShortcutId("ui.tree.activate")), _) => {
                    let Some(id) = current else { return };
                    if keyboard_selected.peek() != id {
                        keyboard_selected.set(id);
                        if let Some(on_select) = &on_select {
                            on_select.emit(id);
                        }
                    }
                }
                (None, ui_core::Event::Text(text)) => {
                    let entries: Vec<_> = visible
                        .iter()
                        .map(|entry| (entry.item.id, entry.item.label.clone(), entry.item.disabled))
                        .collect();
                    state.search(&entries, text, event.time);
                }
                _ => return,
            }
            event.stop();
            keyboard_navigation.set(state);
        });
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::Event;
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    const A: Id = Id::str("a");
    const A1: Id = Id::str("a1");
    const A2: Id = Id::str("a2");
    const B: Id = Id::str("b");
    const B1: Id = Id::str("b1");

    fn items() -> Vec<TreeItem> {
        vec![
            TreeItem::new(A, "Alpha").children([
                TreeItem::new(A1, "Alpha one"),
                TreeItem::new(A2, "Alpha two"),
            ]),
            TreeItem::new(B, "Beta").child(TreeItem::new(B1, "Beta one")),
        ]
    }

    #[test]
    fn a_tree_is_one_stop_and_arrows_expand_select_and_leave() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let selected = Signal::new(frame.signals(), Id::str("selected"), || A);
        let selected_handle = selected.clone();
        let before = Rc::new(std::cell::Cell::new(0));
        let after = Rc::new(std::cell::Cell::new(0));
        let build = {
            let before = before.clone();
            let after = after.clone();
            move |frame: &mut TemplateFrame, time| {
                let before = before.clone();
                let after = after.clone();
                let selected = selected.clone();
                frame.build((400, 300), 1.0, time, 0.0, None, move |_| {
                    View::column()
                        .child(super::super::Button::new("Before").on_click(move || {
                            before.set(before.get() + 1);
                        }))
                        .child(Tree::new(selected.clone(), items()).expanded([A]))
                        .child(super::super::Button::new("After").on_click(move || {
                            after.set(after.get() + 1);
                        }))
                        .into()
                });
            }
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Down });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected_handle.get(), A1, "Down entered the expanded child");

        frame.handle(&Event::KeyPressed { key: Key::Left });
        frame.handle(&Event::KeyPressed { key: Key::Left });
        build(&mut frame, 0.1);
        frame.handle(&Event::KeyPressed { key: Key::Down });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            selected_handle.get(),
            B,
            "Left collapsed the parent, so Down skipped its children"
        );

        frame.handle(&Event::KeyPressed { key: Key::Right });
        build(&mut frame, 0.2);
        frame.handle(&Event::KeyPressed { key: Key::Down });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            selected_handle.get(),
            B1,
            "Right opened Beta and Down entered it"
        );

        frame.handle(&Event::KeyPressed { key: Key::Home });
        frame.handle(&Event::Text("beta".into()));
        assert_eq!(
            selected_handle.get(),
            B1,
            "typeahead moved without selecting"
        );
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            selected_handle.get(),
            B,
            "Enter selected the typeahead match"
        );

        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(after.get(), 1, "Tab leaves the tree for the next control");
    }
}
