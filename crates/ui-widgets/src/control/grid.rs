//! A row-major grid that is one tab stop and keeps one active cell.

use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::ShortcutId;
use ui_core::view::Role;
use ui_core::{
    Component, Cx, ElementRef, EventHandler, Focusability, Id, Identity, Interactive, Key,
    KeyChord, Keyed, Modifiers, NodeElement, ParentElement, RootAttributes, View,
};

/// One cell in a [`Grid`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridCell {
    id: Id,
    label: String,
    disabled: bool,
}

impl GridCell {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            disabled: false,
        }
    }

    /// Keep the cell visible but inert.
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

/// A row-major grid that is one tab stop.
///
/// The container holds focus and names the active cell through
/// `active_descendant`. Left and Right stay inside the current row; Up and
/// Down stay inside the current column; PageUp and PageDown move ten rows;
/// Home and End reach the row edges; Control+Home and Control+End reach the
/// whole grid; Enter or F2 asks the owner to enter the active cell's content.
/// Disabled cells are skipped without leaving the row or column.
///
/// Appearance stays in the stylesheet through `ui-grid` and `ui-grid-cell`.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Grid {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    columns: usize,
    cells: Vec<GridCell>,
    #[ui(events)]
    on_activate: Option<EventHandler<Id>>,
}

impl Grid {
    pub fn new(columns: usize, cells: impl IntoIterator<Item = GridCell>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            columns,
            cells: cells.into_iter().collect(),
            on_activate: None,
        }
    }

    /// Hear the active cell when Enter or F2 enters it.
    pub fn on_activate(mut self, action: impl Fn(Id) + 'static) -> Self {
        self.on_activate = Some(EventHandler::new(action));
        self
    }
}

fn row_count(cells: usize, columns: usize) -> usize {
    if columns == 0 {
        0
    } else {
        cells.div_ceil(columns)
    }
}

fn eligible(cells: &[GridCell], id: Id) -> bool {
    cells.iter().any(|cell| cell.id == id && !cell.disabled)
}

fn first_eligible(cells: &[GridCell]) -> Option<Id> {
    cells.iter().find(|cell| !cell.disabled).map(|cell| cell.id)
}

fn last_eligible(cells: &[GridCell]) -> Option<Id> {
    cells
        .iter()
        .rev()
        .find(|cell| !cell.disabled)
        .map(|cell| cell.id)
}

fn position(cells: &[GridCell], id: Id) -> Option<usize> {
    cells.iter().position(|cell| cell.id == id)
}

fn row_start(cells: &[GridCell], columns: usize, row: usize) -> Option<Id> {
    if columns == 0 {
        return None;
    }
    let start = row * columns;
    let end = (start + columns).min(cells.len());
    (start..end)
        .find(|index| !cells[*index].disabled)
        .map(|index| cells[index].id)
}

fn row_end(cells: &[GridCell], columns: usize, row: usize) -> Option<Id> {
    if columns == 0 {
        return None;
    }
    let start = row * columns;
    let end = (start + columns).min(cells.len());
    (start..end)
        .rev()
        .find(|index| !cells[*index].disabled)
        .map(|index| cells[index].id)
}

fn horizontal(cells: &[GridCell], columns: usize, from: usize, forward: bool) -> Option<Id> {
    if columns == 0 {
        return None;
    }
    let row = from / columns;
    let start = row * columns;
    let end = (start + columns).min(cells.len());
    if forward {
        (from + 1..end)
            .find(|index| !cells[*index].disabled)
            .map(|index| cells[index].id)
    } else {
        (start..from)
            .rev()
            .find(|index| !cells[*index].disabled)
            .map(|index| cells[index].id)
    }
}

fn vertical(cells: &[GridCell], columns: usize, from: usize, forward: bool) -> Option<Id> {
    if columns == 0 {
        return None;
    }
    let mut index = from;
    loop {
        index = if forward {
            match index.checked_add(columns) {
                Some(next) if next < cells.len() => next,
                _ => return None,
            }
        } else {
            match index.checked_sub(columns) {
                Some(next) => next,
                None => return None,
            }
        };
        if !cells[index].disabled {
            return Some(cells[index].id);
        }
    }
}

fn page(cells: &[GridCell], columns: usize, from: usize, rows: usize, forward: bool) -> Option<Id> {
    if columns == 0 {
        return None;
    }
    let column = from % columns;
    let current_row = from / columns;
    let target_row = if forward {
        (current_row + rows).min(row_count(cells.len(), columns).saturating_sub(1))
    } else {
        current_row.saturating_sub(rows)
    };
    let mut index = (target_row * columns + column).min(cells.len().saturating_sub(1));
    loop {
        if !cells[index].disabled {
            return Some(cells[index].id);
        }
        index = if forward {
            match index.checked_add(columns) {
                Some(next) if next < cells.len() => next,
                _ => return None,
            }
        } else {
            match index.checked_sub(columns) {
                Some(next) => next,
                None => return None,
            }
        };
    }
}

impl Component for Grid {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let focused = cx.focused_in_component();
        let active = cx.use_signal(Id::str("ui-grid/active"), || None::<Id>);
        let first = first_eligible(&self.cells);
        let current = if focused {
            active
                .get()
                .filter(|id| eligible(&self.cells, *id))
                .or(first)
        } else {
            first
        };
        if active.peek() != current {
            active.set(current);
        }
        let references: Vec<_> = self
            .cells
            .iter()
            .map(|cell| {
                let reference = cx
                    .use_signal(Id::of(("ui-grid/cell", cell.id)), ElementRef::new)
                    .get();
                (cell.id, reference)
            })
            .collect();
        let mut root = ui_core::div()
            .column()
            .class("ui-grid")
            .role(Role::GRID)
            .focusability(if current.is_some() {
                Focusability::Sequential
            } else {
                Focusability::None
            });
        if let Some((_, reference)) = references.iter().find(|(id, _)| Some(*id) == current) {
            root = root.active_descendant(reference);
        }

        let columns = self.columns.max(1);
        for row in self.cells.chunks(columns) {
            let mut line = ui_core::div().row().class("ui-grid-row").role(Role::ROW);
            for cell in row {
                let active_cell = current == Some(cell.id);
                let mut view = ui_core::div()
                    .class("ui-grid-cell")
                    .class(if active_cell {
                        "active-cell"
                    } else {
                        "inactive-cell"
                    })
                    .class(if focused && active_cell && cx.focus_visible() {
                        "keyboard-active"
                    } else {
                        "pointer-active"
                    })
                    .role(Role::GRID_CELL)
                    .key(cell.id)
                    .accessible_name(cell.label.clone())
                    .disabled(cell.disabled)
                    .focusability(Focusability::None);
                if let Some((_, reference)) = references.iter().find(|(id, _)| *id == cell.id) {
                    view = view.bind(reference);
                }
                view = view.child(ui_core::text(cell.label.clone()).class("label"));
                line = line.child(view);
            }
            root = root.child(line);
        }

        for (key, modifiers, command) in [
            (Key::Left, Modifiers::NONE, "ui.grid.left"),
            (Key::Right, Modifiers::NONE, "ui.grid.right"),
            (Key::Up, Modifiers::NONE, "ui.grid.up"),
            (Key::Down, Modifiers::NONE, "ui.grid.down"),
            (Key::PageUp, Modifiers::NONE, "ui.grid.page-up"),
            (Key::PageDown, Modifiers::NONE, "ui.grid.page-down"),
            (Key::Home, Modifiers::NONE, "ui.grid.row-start"),
            (Key::End, Modifiers::NONE, "ui.grid.row-end"),
            (
                Key::Home,
                Modifiers {
                    ctrl: true,
                    ..Modifiers::NONE
                },
                "ui.grid.start",
            ),
            (
                Key::End,
                Modifiers {
                    ctrl: true,
                    ..Modifiers::NONE
                },
                "ui.grid.end",
            ),
            (Key::Enter, Modifiers::NONE, "ui.grid.activate"),
            (Key::Function(2), Modifiers::NONE, "ui.grid.activate"),
        ] {
            root = root.shortcut(KeyChord::new(key, modifiers), ShortcutId(command));
        }

        let keyboard_active = active.clone();
        let keyboard_cells = self.cells.clone();
        let keyboard_on_activate = self.on_activate.clone();
        let keyboard_columns = self.columns.max(1);
        root = root.on(EventKind::Shortcut, move |event| {
            let Some(command) = event.shortcut.map(|id| id.0) else {
                return;
            };
            if !command.starts_with("ui.grid.") {
                return;
            }
            let current = keyboard_active
                .peek()
                .filter(|id| eligible(&keyboard_cells, *id))
                .or_else(|| first_eligible(&keyboard_cells));
            if command == "ui.grid.activate" {
                event.stop();
                let Some(current) = current else {
                    return;
                };
                if let Some(on_activate) = &keyboard_on_activate {
                    on_activate.emit(current);
                }
                return;
            }
            let Some(current) = current else {
                return;
            };
            let Some(index) = position(&keyboard_cells, current) else {
                return;
            };
            let row = index / keyboard_columns;
            let next = match command {
                "ui.grid.left" => horizontal(&keyboard_cells, keyboard_columns, index, false),
                "ui.grid.right" => horizontal(&keyboard_cells, keyboard_columns, index, true),
                "ui.grid.up" => vertical(&keyboard_cells, keyboard_columns, index, false),
                "ui.grid.down" => vertical(&keyboard_cells, keyboard_columns, index, true),
                "ui.grid.page-up" => page(&keyboard_cells, keyboard_columns, index, 10, false),
                "ui.grid.page-down" => page(&keyboard_cells, keyboard_columns, index, 10, true),
                "ui.grid.row-start" => row_start(&keyboard_cells, keyboard_columns, row),
                "ui.grid.row-end" => row_end(&keyboard_cells, keyboard_columns, row),
                "ui.grid.start" => first_eligible(&keyboard_cells),
                "ui.grid.end" => last_eligible(&keyboard_cells),
                _ => None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::Event;
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    const A: Id = Id::str("a");
    const B: Id = Id::str("b");
    const C: Id = Id::str("c");
    const D: Id = Id::str("d");
    const E: Id = Id::str("e");
    const F: Id = Id::str("f");
    const G: Id = Id::str("g");

    fn cells() -> Vec<GridCell> {
        vec![
            GridCell::new(A, "A"),
            GridCell::new(B, "B"),
            GridCell::new(C, "C"),
            GridCell::new(D, "D"),
            GridCell::new(E, "E"),
            GridCell::new(F, "F"),
            GridCell::new(G, "G"),
        ]
    }

    fn ctrl(key: Key) -> [Event; 3] {
        [
            Event::Modifiers(Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            }),
            Event::KeyPressed { key },
            Event::Modifiers(Modifiers::NONE),
        ]
    }

    #[test]
    fn a_grid_is_one_stop_and_moves_by_row_and_column() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let entered = Rc::new(RefCell::new(Vec::new()));
        let after = Rc::new(std::cell::Cell::new(0));
        let build = {
            let entered = entered.clone();
            let after = after.clone();
            move |frame: &mut TemplateFrame, time| {
                let entered = entered.clone();
                let after = after.clone();
                frame.build((400, 300), 1.0, time, 0.0, None, move |_| {
                    View::column()
                        .child(super::super::Button::new("Before").on_click(|| {}))
                        .child(Grid::new(3, cells()).on_activate(move |id| {
                            entered.borrow_mut().push(id);
                        }))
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
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(entered.borrow().as_slice(), &[A], "entry is the first cell");

        frame.handle(&Event::KeyPressed { key: Key::Right });
        frame.handle(&Event::KeyPressed { key: Key::Down });
        frame.handle(&Event::KeyPressed {
            key: Key::Function(2),
        });
        assert_eq!(
            entered.borrow().last(),
            Some(&E),
            "Right then Down reached E"
        );

        frame.handle(&Event::KeyPressed { key: Key::Home });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&D),
            "Home reached the row start"
        );

        frame.handle(&Event::KeyPressed { key: Key::End });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(entered.borrow().last(), Some(&F), "End reached the row end");

        frame.handle(&Event::KeyPressed { key: Key::Down });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&F),
            "Down stopped at the short row"
        );

        for event in ctrl(Key::Home) {
            frame.handle(&event);
        }
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&A),
            "Control+Home reached the grid start"
        );

        for event in ctrl(Key::End) {
            frame.handle(&event);
        }
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&G),
            "Control+End reached the grid end"
        );

        frame.handle(&Event::KeyPressed { key: Key::PageUp });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&A),
            "PageUp clamped at the first row"
        );

        frame.handle(&Event::KeyPressed { key: Key::PageDown });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&G),
            "PageDown clamped at the last row"
        );

        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(after.get(), 1, "Tab leaves the grid for the next control");
    }

    #[test]
    fn disabled_cells_are_skipped_within_their_row_and_column() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let entered = Rc::new(RefCell::new(Vec::new()));
        let build = {
            let entered = entered.clone();
            move |frame: &mut TemplateFrame, time| {
                let entered = entered.clone();
                frame.build((400, 300), 1.0, time, 0.0, None, move |_| {
                    Grid::new(
                        3,
                        [
                            GridCell::new(A, "A"),
                            GridCell::new(B, "B"),
                            GridCell::new(C, "C").disabled(true),
                            GridCell::new(D, "D").disabled(true),
                            GridCell::new(E, "E"),
                            GridCell::new(F, "F"),
                            GridCell::new(G, "G"),
                        ],
                    )
                    .on_activate(move |id| entered.borrow_mut().push(id))
                    .into()
                });
            }
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Tab });
        frame.handle(&Event::KeyPressed { key: Key::Right });
        frame.handle(&Event::KeyPressed { key: Key::Right });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&B),
            "Right stops at the disabled last cell instead of crossing rows"
        );

        frame.handle(&Event::KeyPressed { key: Key::Down });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&E),
            "Down stays in the column and reaches the enabled cell"
        );

        for event in ctrl(Key::Home) {
            frame.handle(&event);
        }
        frame.handle(&Event::KeyPressed { key: Key::Down });
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(
            entered.borrow().last(),
            Some(&G),
            "Down skips the disabled cell in its column"
        );
    }
}
