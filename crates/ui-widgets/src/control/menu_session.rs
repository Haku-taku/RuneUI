//! Stable-key menu navigation independent of presentation and command execution.

use std::collections::HashMap;
use std::rc::Rc;

use ui_core::Id;
use ui_core::menu::{MenuCheck, MenuItem, MenuRow};

/// Initial eligible row requested by a menu trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuEntryFocus {
    #[default]
    First,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Navigation {
    Previous,
    Next,
    First,
    Last,
    Open,
    Close,
    Activate,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MenuSession {
    items: Rc<Vec<MenuItem>>,
    index: Rc<MenuIndex>,
    levels: Vec<Level>,
    selected: bool,
    query: String,
    query_time: Option<f64>,
}

impl PartialEq for MenuSession {
    fn eq(&self, other: &Self) -> bool {
        (Rc::ptr_eq(&self.items, &other.items) || self.items == other.items)
            && (Rc::ptr_eq(&self.index, &other.index) || self.index == other.index)
            && self.levels == other.levels
            && self.selected == other.selected
            && self.query == other.query
            && self.query_time == other.query_time
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct MenuIndex {
    root: LevelIndex,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct LevelIndex {
    children: HashMap<Id, LevelIndex>,
    positions: HashMap<Id, usize>,
    eligible: Vec<Id>,
    eligible_positions: HashMap<Id, usize>,
    check_column: bool,
    fixed: bool,
    virtual_items: Option<Rc<super::VirtualItems>>,
}

impl MenuIndex {
    fn new(items: &[MenuItem]) -> Self {
        fn visit(items: &[MenuItem]) -> LevelIndex {
            let eligible: Vec<_> = items
                .iter()
                .filter(|item| eligible(item))
                .map(|item| item.id)
                .collect();
            LevelIndex {
                children: items
                    .iter()
                    .filter_map(|item| match &item.kind {
                        MenuRow::Submenu(children) => Some((item.id, visit(children))),
                        _ => None,
                    })
                    .collect(),
                positions: items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| (item.id, index))
                    .collect(),
                eligible_positions: eligible
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, key)| (key, index))
                    .collect(),
                eligible,
                check_column: items
                    .iter()
                    .any(|item| item.check.is_some() || item.checked),
                fixed: items.iter().all(|item| {
                    matches!(item.kind, MenuRow::Item)
                        && !item.compact
                        && item.reason.is_none()
                        && item.accelerator.is_none()
                }),
                virtual_items: match super::VirtualItems::new(
                    items
                        .iter()
                        .filter(|item| !matches!(item.kind, MenuRow::Separator))
                        .map(|item| item.id),
                ) {
                    Ok(items) => Some(Rc::new(items)),
                    Err(error) => {
                        log::warn!("menu virtual keys rejected: {error}");
                        None
                    }
                },
            }
        }
        Self { root: visit(items) }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Level {
    parent: Option<Id>,
    active: Option<Id>,
}

impl MenuSession {
    pub(crate) fn same_source(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.items, &other.items)
            && self
                .levels
                .iter()
                .map(|level| level.parent)
                .eq(other.levels.iter().map(|level| level.parent))
    }

    pub(crate) fn synchronize(&mut self, items: &Rc<Vec<MenuItem>>, entry: MenuEntryFocus) {
        if (Rc::ptr_eq(&self.items, items) || self.items == *items) && !self.levels.is_empty() {
            return;
        }
        self.items = Rc::clone(items);
        self.index = Rc::new(MenuIndex::new(items));
        if self.levels.is_empty() {
            let active = edge(items, entry == MenuEntryFocus::Last);
            self.levels.push(Level {
                active,
                ..Level::default()
            });
        }
        let mut depth = 0;
        while depth < self.levels.len() {
            let rows = self.items(depth);
            let active = self
                .active(depth)
                .filter(|key| rows.iter().any(|item| item.id == *key && eligible(item)))
                .or_else(|| edge(rows, false));
            if let Some(level) = self.levels.get_mut(depth) {
                level.active = active;
            }
            let next = self.parent(depth + 1);
            let valid = next.is_some_and(|key| {
                self.items(depth).iter().any(|item| {
                    item.id == key
                        && eligible(item)
                        && matches!(&item.kind, MenuRow::Submenu(children) if !children.is_empty())
                })
            });
            if !valid {
                self.levels.truncate(depth + 1);
                break;
            }
            depth += 1;
        }
    }

    pub(crate) fn active(&self, depth: usize) -> Option<Id> {
        self.levels.get(depth).and_then(|level| level.active)
    }

    fn level_index(&self, depth: usize) -> Option<&LevelIndex> {
        let mut index = &self.index.root;
        for level in self.levels.get(..=depth)?.iter().skip(1) {
            index = index.children.get(&level.parent?)?;
        }
        Some(index)
    }

    pub(crate) fn fixed_items(&self, depth: usize) -> Option<Rc<super::VirtualItems>> {
        let index = self.level_index(depth)?;
        index.fixed.then(|| index.virtual_items.clone()).flatten()
    }

    pub(crate) fn check_column(&self, depth: usize) -> bool {
        self.level_index(depth)
            .is_some_and(|index| index.check_column)
    }

    fn item(&self, depth: usize, key: Id) -> Option<&MenuItem> {
        self.items(depth)
            .get(*self.level_index(depth)?.positions.get(&key)?)
    }

    pub(crate) fn parent(&self, depth: usize) -> Option<Id> {
        self.levels.get(depth).and_then(|level| level.parent)
    }

    pub(crate) fn depth(&self) -> usize {
        self.levels.len()
    }

    pub(crate) fn items(&self, depth: usize) -> &[MenuItem] {
        let mut items = self.items.as_slice();
        let mut index = &self.index.root;
        for level in self.levels.iter().take(depth + 1).skip(1) {
            let Some(MenuItem {
                kind: MenuRow::Submenu(children),
                ..
            }) = level
                .parent
                .and_then(|key| index.positions.get(&key))
                .and_then(|position| items.get(*position))
            else {
                return &[];
            };
            let Some(child_index) = level.parent.and_then(|key| index.children.get(&key)) else {
                return &[];
            };
            index = child_index;
            items = children;
        }
        items
    }

    pub(crate) fn navigate(
        &mut self,
        depth: usize,
        navigation: Navigation,
    ) -> Option<(Id, Option<bool>)> {
        if self.selected {
            return None;
        }
        if matches!(navigation, Navigation::Open | Navigation::Activate) {
            let key = self.active(depth)?;
            if navigation == Navigation::Open
                && !self
                    .items(depth)
                    .iter()
                    .any(|item| item.id == key && matches!(item.kind, MenuRow::Submenu(_)))
            {
                return None;
            }
            return self.invoke(depth, key);
        }
        if navigation == Navigation::Close {
            self.close(depth);
            return None;
        }
        let index = self.level_index(depth)?;
        let keys = &index.eligible;
        let position = self
            .active(depth)
            .and_then(|key| index.eligible_positions.get(&key).copied());
        let key = match navigation {
            Navigation::First => keys.first(),
            Navigation::Last => keys.last(),
            Navigation::Next => position
                .and_then(|index| keys.get(index + 1))
                .or_else(|| keys.first()),
            Navigation::Previous => position
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| keys.get(index))
                .or_else(|| keys.last()),
            _ => None,
        }
        .copied();
        if let Some(level) = self.levels.get_mut(depth) {
            level.active = key;
        }
        self.levels.truncate(depth + 1);
        self.query.clear();
        None
    }

    pub(crate) fn invoke(&mut self, depth: usize, key: Id) -> Option<(Id, Option<bool>)> {
        if self.selected {
            return None;
        }
        let item = self.item(depth, key).filter(|item| eligible(item))?;
        if let MenuRow::Submenu(children) = &item.kind {
            if children.is_empty() {
                return None;
            }
            let active = edge(children, false);
            if let Some(level) = self.levels.get_mut(depth) {
                level.active = Some(key);
            }
            self.levels.truncate(depth + 1);
            self.levels.push(Level {
                parent: Some(key),
                active,
            });
            self.query.clear();
            return None;
        }
        let checked = item.check.map(|check| match check {
            MenuCheck::Checkbox => !item.checked,
            MenuCheck::Radio { .. } => true,
        });
        self.selected = true;
        Some((key, checked))
    }

    /// Called only after the pointer position changes, including within one row.
    pub(crate) fn pointer(&mut self, depth: usize, key: Option<Id>) {
        if self.levels.get(depth).is_none() || self.selected {
            return;
        }
        let Some(key) = key.filter(|key| self.item(depth, *key).is_some_and(eligible)) else {
            return;
        };
        if let Some(level) = self.levels.get_mut(depth) {
            level.active = Some(key);
        }
        if self.parent(depth + 1) != Some(key) {
            self.levels.truncate(depth + 1);
            if self.item(depth, key).is_some_and(
                |item| matches!(&item.kind, MenuRow::Submenu(children) if !children.is_empty()),
            ) {
                self.levels.push(Level {
                    parent: Some(key),
                    ..Level::default()
                });
            }
        }
        self.query.clear();
    }

    pub(crate) fn search(&mut self, depth: usize, text: &str, now: f64) {
        if self.selected
            || !now.is_finite()
            || text.is_empty()
            || text.chars().any(char::is_control)
        {
            return;
        }
        if self
            .query_time
            .is_none_or(|time| now < time || now - time > 1.0)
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
        let rows = self.items(depth);
        let current = self
            .active(depth)
            .and_then(|key| rows.iter().position(|item| item.id == key));
        let start = if repeated {
            current.map_or(0, |index| index + 1)
        } else {
            current.unwrap_or(0)
        };
        let key = (start..rows.len())
            .chain(0..start.min(rows.len()))
            .filter_map(|index| rows.get(index))
            .find(|item| eligible(item) && item.label.to_lowercase().starts_with(&prefix))
            .map(|item| item.id);
        if let Some(key) = key {
            if let Some(level) = self.levels.get_mut(depth) {
                level.active = Some(key);
            }
            self.levels.truncate(depth + 1);
        }
    }
    pub(crate) fn close(&mut self, depth: usize) {
        self.levels.truncate(depth.max(1));
        self.query.clear();
        self.query_time = None;
    }
}

fn eligible(item: &MenuItem) -> bool {
    item.enabled && !matches!(item.kind, MenuRow::Separator)
}

fn edge(items: &[MenuItem], last: bool) -> Option<Id> {
    if last {
        items.iter().rev().find(|item| eligible(item))
    } else {
        items.iter().find(|item| eligible(item))
    }
    .map(|item| item.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(value: &'static str) -> Id {
        Id::str(value)
    }
    fn items() -> Vec<MenuItem> {
        vec![
            MenuItem::new(id("a"), "Alpha"),
            MenuItem::new(id("disabled"), "Absent").disabled(),
            MenuItem::separator(),
            MenuItem::submenu(
                id("sub"),
                "Branches",
                vec![
                    MenuItem::new(id("b"), "Beta").checkable(false),
                    MenuItem::submenu(
                        id("nested"),
                        "More",
                        vec![MenuItem::new(id("c"), "Choice").radio(id("group"), false)],
                    ),
                ],
            ),
            MenuItem::new(id("z"), "Alpine"),
        ]
    }

    #[test]
    fn navigation_keeps_keys_through_reordering_and_invalidates_removed_ancestors() {
        let mut state = MenuSession::default();
        let mut rows = items();
        state.synchronize(&Rc::new(rows.clone()), MenuEntryFocus::First);
        state.navigate(0, Navigation::Next);
        assert_eq!(
            state.active(0),
            Some(id("sub")),
            "skip disabled and separator"
        );
        state.navigate(0, Navigation::Open);
        state.navigate(1, Navigation::Next);
        state.navigate(1, Navigation::Open);
        assert_eq!(state.depth(), 3);
        assert_eq!(state.active(2), Some(id("c")));
        rows.swap(0, 3);
        state.synchronize(&Rc::new(rows.clone()), MenuEntryFocus::First);
        assert_eq!(state.active(0), Some(id("sub")));
        assert_eq!(state.depth(), 3, "order is not identity");
        if let Some(item) = rows.iter_mut().find(|item| item.id == id("sub")) {
            item.enabled = false;
        }
        state.synchronize(&Rc::new(rows.clone()), MenuEntryFocus::First);
        assert_eq!(
            state.depth(),
            1,
            "unavailable ancestor closes every descendant"
        );
        assert_ne!(state.active(0), Some(id("sub")));
    }

    #[test]
    fn pointer_movement_and_typeahead_do_not_replay_actions_or_mutate_owner_values() {
        let mut state = MenuSession::default();
        state.synchronize(&Rc::new(items()), MenuEntryFocus::First);
        state.pointer(0, Some(id("a")));
        state.navigate(0, Navigation::Last);
        assert_eq!(
            state.active(0),
            Some(id("z")),
            "stationary pointer does not undo keyboard"
        );
        state.pointer(0, Some(id("a")));
        assert_eq!(
            state.active(0),
            Some(id("a")),
            "movement within the previous row restores pointer navigation"
        );
        state.navigate(0, Navigation::Last);
        state.search(0, "a", 1.0);
        assert_eq!(state.active(0), Some(id("a")));
        state.search(0, "a", 1.2);
        assert_eq!(state.active(0), Some(id("z")), "repeated character cycles");
        state.search(0, "br", 3.0);
        assert_eq!(
            state.active(0),
            Some(id("sub")),
            "injected timeout resets prefix"
        );
        state.navigate(0, Navigation::Activate);
        assert_eq!(state.invoke(1, id("b")), Some((id("b"), Some(true))));
        assert!(
            !state.items(1).first().expect("checkbox").checked,
            "owner remains writer"
        );
        assert_eq!(state.invoke(1, id("b")), None, "one selection per session");
        assert_eq!(state.invoke(0, id("disabled")), None);
    }
}
