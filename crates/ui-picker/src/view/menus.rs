use super::prelude::*;
use super::*;

/// A row of the picker's own context menu, worded and bound for the command it runs.
pub(super) fn command_item(
    cx: &Cx<'_>,
    command: crate::MenuCommand,
    message: Msg,
    chord: Option<(KeyChord, &str)>,
) -> MenuItem {
    let mut item = MenuItem::new(command.id(), cx.msg(message));
    if let Some((chord, label)) = chord {
        item = if chord.key == Key::Enter && chord.mods == Modifiers::NONE {
            item.with_shortcut(label)
        } else {
            item.with_chord(chord, label)
        };
    }
    item
}

/// A quick action: a command row the menu draws as an icon cell in its top strip.
pub(super) fn quick_item(
    cx: &Cx<'_>,
    command: crate::MenuCommand,
    message: Msg,
    glyph: &str,
    chord: Option<(KeyChord, &str)>,
) -> MenuItem {
    command_item(cx, command, message, chord).compact(icons::menu_mark(glyph))
}

/// The Undo row: worded by what it would put back, and disabled while the journal is empty.
pub(super) fn undo_item(state: &PickerState, cx: &Cx<'_>, ctrl: Modifiers) -> MenuItem {
    let cause = state.undo.last().map(ui_platform::UndoAction::cause);
    let message = match cause {
        Some(ui_platform::UndoCause::Move) => Msg::PICKER_UNDO_MOVE,
        Some(ui_platform::UndoCause::Rename) => Msg::PICKER_UNDO_RENAME,
        Some(ui_platform::UndoCause::Copy) => Msg::PICKER_UNDO_COPY,
        None => Msg::PICKER_UNDO,
    };
    let item = MenuItem::new(crate::MenuCommand::Undo.id(), cx.msg(message))
        .with_chord(KeyChord::new(Key::Char('z'), ctrl), "Ctrl+Z");
    if cause.is_some() && state.file_operations.is_some() {
        item
    } else {
        item.disabled()
    }
}

/// Open the picker's own menu for a press that landed at `at`.
pub(super) fn open_context_menu(state: &mut PickerState, at: Point, target: crate::MenuTarget) {
    state.menu_point = at;
    let (owner, destination) = match &target {
        crate::MenuTarget::Row(index) => {
            let entry = state.model.rows().get(*index).cloned();
            let destination = entry
                .as_ref()
                .filter(|entry| entry.directory)
                .map(|entry| entry.path.clone())
                .unwrap_or_else(|| state.model.path().to_path_buf());
            let owner = match &entry {
                Some(entry) if state.layout == Layout::Grid => ids::grid_cell_id(entry),
                Some(entry) => ids::row_id(entry),
                None => ids::list_id(state.model.path()),
            };
            (owner, destination)
        }
        crate::MenuTarget::Folder => (
            ids::list_id(state.model.path()),
            state.model.path().to_path_buf(),
        ),
        crate::MenuTarget::Place { owner, path } => (*owner, path.clone()),
    };
    state.menu_destination = destination;
    state.menu_open = Some(crate::OpenMenu { owner, target });
    state.menu_epoch = state.menu_epoch.wrapping_add(1);
    state.dirty = true;
}

/// The menu a right press opens: the row's verbs, the folder's when the press missed every
/// row, or the folder a sidebar row stands for.
pub(super) fn context_menu_items(
    state: &mut PickerState,
    cx: &Cx<'_>,
    target: &crate::MenuTarget,
) -> Vec<MenuItem> {
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::NONE
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    let row = match target {
        crate::MenuTarget::Row(index) => Some(*index),
        _ => None,
    };
    let selection = state.model.selection_paths();
    let has = !selection.is_empty();
    let shell_paths = state.shell_paths(target);
    let single = selection.len() == 1;
    let operations = state.file_operations.clone();
    let destination = state.menu_destination.clone();
    let mut items: Vec<MenuItem> = Vec::new();
    if let Some(index) = row {
        let directory = state
            .model
            .rows()
            .get(index)
            .is_some_and(|entry| entry.directory);
        items.push(
            command_item(
                cx,
                crate::MenuCommand::Open,
                Msg::PICKER_OPEN,
                Some((KeyChord::new(Key::Enter, Modifiers::NONE), "Enter")),
            )
            .default_row(),
        );
        items.push(MenuItem::separator());
        let cut = quick_item(
            cx,
            crate::MenuCommand::Cut,
            Msg::PICKER_CUT,
            "content_cut",
            Some((KeyChord::new(Key::Char('x'), ctrl), "Ctrl+X")),
        );
        items.push(if has { cut } else { cut.disabled() });
        let copy = quick_item(
            cx,
            crate::MenuCommand::Copy,
            Msg::PICKER_COPY,
            "content_copy",
            Some((KeyChord::new(Key::Char('c'), ctrl), "Ctrl+C")),
        );
        items.push(if has { copy } else { copy.disabled() });
        if directory {
            let paste = quick_item(
                cx,
                crate::MenuCommand::Paste,
                Msg::PICKER_PASTE,
                "content_paste",
                Some((KeyChord::new(Key::Char('v'), ctrl), "Ctrl+V")),
            );
            items.push(if operations.is_some() {
                paste
            } else {
                paste.disabled()
            });
        }
        let rename = quick_item(
            cx,
            crate::MenuCommand::Rename,
            Msg::PICKER_RENAME,
            "drive_file_rename_outline",
            Some((KeyChord::new(Key::Function(2), Modifiers::NONE), "F2")),
        );
        items.push(if single { rename } else { rename.disabled() });
        let trash = quick_item(
            cx,
            crate::MenuCommand::Trash,
            Msg::PICKER_TRASH,
            "delete",
            Some((KeyChord::new(Key::Delete, Modifiers::NONE), "Delete")),
        );
        items.push(if has && operations.is_some() {
            trash
        } else {
            trash.disabled()
        });
        items.push(MenuItem::separator());
        let move_to = command_item(cx, crate::MenuCommand::MoveTo, Msg::PICKER_MOVE_TO, None);
        items.push(if has && operations.is_some() {
            move_to
        } else {
            move_to.disabled()
        });
        let copy_to = command_item(cx, crate::MenuCommand::CopyTo, Msg::PICKER_COPY_TO, None);
        items.push(if has && operations.is_some() {
            copy_to
        } else {
            copy_to.disabled()
        });
        items.push(MenuItem::separator());
        let delete = command_item(
            cx,
            crate::MenuCommand::Delete,
            Msg::PICKER_DELETE,
            Some((KeyChord::new(Key::Delete, shift), "Shift+Delete")),
        );
        items.push(if has && operations.is_some() {
            delete
        } else {
            delete.disabled()
        });
        items.push(MenuItem::separator());
        let hard_reason = if operations.as_ref().is_some_and(|operations| {
            !operations.supports_links(ui_platform::file_operation::LinkKind::Hard)
        }) {
            Some(Msg::PICKER_LINK_UNSUPPORTED)
        } else if state
            .model
            .selection_entries()
            .iter()
            .any(|entry| entry.directory)
        {
            Some(Msg::PICKER_LINK_FILES_ONLY)
        } else if !operations.as_ref().is_some_and(|operations| {
            selection
                .iter()
                .all(|path| operations.same_volume(path.parent().unwrap_or(path), &destination))
        }) {
            Some(Msg::PICKER_LINK_ACROSS_VOLUMES)
        } else {
            None
        };
        let link = command_item(
            cx,
            crate::MenuCommand::CreateLink,
            Msg::PICKER_CREATE_LINK,
            None,
        );
        let link = if operations.as_ref().is_some_and(|operations| {
            !operations.supports_links(ui_platform::file_operation::LinkKind::Symbolic)
        }) {
            link.disabled_because(cx.msg(Msg::PICKER_SYMLINK_UNSUPPORTED))
        } else if has && operations.is_some() {
            link
        } else {
            link.disabled()
        };
        items.push(link);
        let hard = command_item(
            cx,
            crate::MenuCommand::CreateHardLink,
            Msg::PICKER_CREATE_HARD_LINK,
            None,
        );
        items.push(match hard_reason {
            Some(message) => hard.disabled_because(cx.msg(message)),
            None if has && operations.is_some() => hard,
            None => hard.disabled(),
        });
        let paths = command_item(
            cx,
            crate::MenuCommand::CopyPaths,
            Msg::PICKER_COPY_PATH,
            None,
        );
        items.push(if has { paths } else { paths.disabled() });
        let properties = command_item(
            cx,
            crate::MenuCommand::Properties,
            Msg::PICKER_PROPERTIES,
            Some((KeyChord::new(Key::Enter, alt), "Alt+Enter")),
        );
        items.push(if has {
            properties
        } else {
            properties.disabled()
        });
        shell_menu_rows(state, cx, &shell_paths, &mut items);
        items.push(MenuItem::separator());
        items.push(command_item(
            cx,
            crate::MenuCommand::NewFolder,
            Msg::PICKER_NEW_FOLDER,
            Some((KeyChord::new(Key::Char('n'), ctrl_shift), "Ctrl+Shift+N")),
        ));
        items.push(MenuItem::separator());
        items.push(command_item(
            cx,
            crate::MenuCommand::SelectAll,
            Msg::PICKER_SELECT_ALL,
            Some((KeyChord::new(Key::Char('a'), ctrl), "Ctrl+A")),
        ));
        items.push(command_item(
            cx,
            crate::MenuCommand::Invert,
            Msg::PICKER_INVERT_SELECTION,
            None,
        ));
    } else if matches!(target, crate::MenuTarget::Place { .. }) {
        items.push(command_item(
            cx,
            crate::MenuCommand::Open,
            Msg::PICKER_OPEN,
            Some((KeyChord::new(Key::Enter, Modifiers::NONE), "Enter")),
        ));
        items.push(MenuItem::separator());
        if shell_menu_rows(state, cx, &shell_paths, &mut items) {
            items.push(MenuItem::separator());
        }
        items.push(command_item(
            cx,
            crate::MenuCommand::Properties,
            Msg::PICKER_PROPERTIES,
            Some((KeyChord::new(Key::Enter, alt), "Alt+Enter")),
        ));
    } else {
        items.push(undo_item(state, cx, ctrl));
        items.push(MenuItem::separator());
        let paste = command_item(
            cx,
            crate::MenuCommand::Paste,
            Msg::PICKER_PASTE,
            Some((KeyChord::new(Key::Char('v'), ctrl), "Ctrl+V")),
        );
        items.push(if operations.is_some() {
            paste
        } else {
            paste.disabled()
        });
        items.push(MenuItem::separator());
        items.push(command_item(
            cx,
            crate::MenuCommand::NewFolder,
            Msg::PICKER_NEW_FOLDER,
            Some((KeyChord::new(Key::Char('n'), ctrl_shift), "Ctrl+Shift+N")),
        ));
        items.push(MenuItem::separator());
        items.push(command_item(
            cx,
            crate::MenuCommand::SelectAll,
            Msg::PICKER_SELECT_ALL,
            Some((KeyChord::new(Key::Char('a'), ctrl), "Ctrl+A")),
        ));
        items.push(command_item(
            cx,
            crate::MenuCommand::Invert,
            Msg::PICKER_INVERT_SELECTION,
            None,
        ));
        items.push(MenuItem::separator());
        items.push(
            command_item(
                cx,
                crate::MenuCommand::ShowHidden,
                Msg::PICKER_SHOW_HIDDEN,
                None,
            )
            .checkable(state.model.show_hidden()),
        );
        items.push(command_item(
            cx,
            crate::MenuCommand::Refresh,
            Msg::PICKER_REFRESH,
            None,
        ));
        items.push(command_item(
            cx,
            crate::MenuCommand::Properties,
            Msg::PICKER_PROPERTIES,
            Some((KeyChord::new(Key::Enter, alt), "Alt+Enter")),
        ));
        items.push(MenuItem::separator());
        shell_menu_rows(state, cx, &shell_paths, &mut items);
    }
    items
}

/// The platform's rows behind one submenu row, plus the native menu's door, for the paths
/// a menu speaks for; every target merges them the same way.
pub(super) fn shell_menu_rows(
    state: &mut PickerState,
    cx: &Cx<'_>,
    shell_paths: &[std::path::PathBuf],
    items: &mut Vec<MenuItem>,
) -> bool {
    let Some(host) = &state.shell_menu else {
        return false;
    };
    if shell_paths.is_empty() || !host.available(shell_paths) {
        return false;
    }
    let merged = state
        .shell_rows
        .as_ref()
        .filter(|shell| shell.paths == shell_paths)
        .map(|shell| (shell.rows.clone(), shell.omitted));
    if let Some((rows, omitted)) = merged {
        let mut next = 0;
        let mut menu = shell_menu_items(state, &rows, &mut next);
        if menu
            .iter()
            .any(|item| item.kind != ui_core::menu::MenuRow::Separator)
        {
            if omitted > 0 {
                menu.push(MenuItem::separator());
                menu.push(
                    MenuItem::new(
                        Id::str("picker/menu/shell-note"),
                        cx.msg(Msg::PICKER_SHELL_PARTIAL),
                    )
                    .disabled(),
                );
            }
            items.push(MenuItem::submenu(
                Id::of(("picker/menu/shell", "root")),
                cx.msg(Msg::PICKER_SHELL_MENU),
                menu,
            ));
        }
    }
    items.push(command_item(
        cx,
        crate::MenuCommand::ShellMenu,
        Msg::PICKER_MORE_OPTIONS,
        None,
    ));
    true
}

/// The platform's rows as this menu's rows, recording the command each one runs.
pub(super) fn shell_menu_items(
    state: &mut PickerState,
    rows: &[ui_platform::ShellMenuRow],
    next: &mut u64,
) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = Vec::with_capacity(rows.len());
    for row in rows {
        if row.separator {
            items.push(MenuItem::separator());
            continue;
        }
        match &row.submenu {
            Some(children) => {
                let children = shell_menu_items(state, children, next);
                if !children
                    .iter()
                    .any(|item| item.kind != ui_core::menu::MenuRow::Separator)
                {
                    continue;
                }
                let id = Id::of(("picker/menu/shell-submenu", *next));
                *next += 1;
                items.push(MenuItem::submenu(
                    id,
                    row.label.clone(),
                    trim_shell_dividers(children),
                ));
            }
            None => {
                let id = Id::of(("picker/menu/shell-row", row.token));
                state.shell_tokens.insert(id, row.token);
                let mut item = MenuItem::new(id, row.label.clone());
                if row.checked {
                    item = item.checked(true);
                }
                if !row.enabled {
                    item = item.disabled();
                }
                items.push(item);
            }
        }
    }
    trim_shell_dividers(items)
}

/// A divider that starts or ends the rows says nothing, and a doubled one even less.
pub(super) fn trim_shell_dividers(items: Vec<MenuItem>) -> Vec<MenuItem> {
    let mut out: Vec<MenuItem> = Vec::with_capacity(items.len());
    for item in items {
        let divider = item.kind == ui_core::menu::MenuRow::Separator;
        let after_divider = out
            .last()
            .is_some_and(|last| last.kind == ui_core::menu::MenuRow::Separator);
        if divider && (out.is_empty() || after_divider) {
            continue;
        }
        out.push(item);
    }
    while out
        .last()
        .is_some_and(|last| last.kind == ui_core::menu::MenuRow::Separator)
    {
        out.pop();
    }
    out
}

pub(super) fn overlays(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> Vec<View> {
    let mut overlays = Vec::new();
    if state.filter_menu {
        overlays.push(filter_menu(context, state, cx));
    }
    if state.open_crumb_menu().is_some() {
        overlays.push(crumb_menu(context, state, cx));
    }
    if let Some(index) = state.choice_menu {
        overlays.push(choice_menu(context, state, cx, index));
    }
    if let Some(menu) = &state.drop_menu {
        overlays.push(drop_menu(context, cx, menu.at));
    }
    if state.menu_open.is_some() {
        overlays.extend(context_menu_views(context, state, cx));
    }
    if state.overwrite_confirm.is_some() {
        overlays.push(overwrite_panel(context, state, cx));
    }
    if state.failures.is_some() {
        overlays.push(failures_panel(context, state, cx));
    }
    if state.delete_ask.is_some() {
        overlays.push(delete_panel(context, state, cx));
    }
    if state.conflict.is_some() {
        overlays.push(conflict_panel(context, state, cx));
    }
    if state.undo_ask.is_some() {
        overlays.push(undo_panel(context, state, cx));
    }
    if state.properties.is_some() {
        overlays.push(properties_panel(context, state, cx));
    }
    if state.transfer.is_some() {
        overlays.push(transfer_panel(context, state, cx));
    }
    overlays
}

/// A menu frame that scrolls once its rows would run past the window.
pub(super) fn filter_menu(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let items = state
        .model
        .filters()
        .iter()
        .enumerate()
        .map(|(index, filter)| {
            MenuItem::new(ids::filter_item_id(index), filter.label.clone()).radio(
                ids::filter_menu_id(),
                state.model.active_filter_index() == Some(index),
            )
        })
        .collect::<Vec<_>>();
    let anchor = cx.use_signal(filter_anchor_id(), ElementRef::new).get();
    let select = context.clone_handle();
    let dismiss = context.clone_handle();
    Menu::new(&anchor, items)
        .key(ids::filter_menu_id())
        .presentation(Presentation::Platform)
        .min_menu_width(228.0)
        .max_menu_height(menu_available_height(context))
        .surface_class(crate::style::MENU)
        .entry_class(crate::style::MENU_ROW)
        .on_select(move |selection| select.activate(selection.id))
        .on_close(move |_| dismiss.dismiss(ids::filter_menu_id()))
        .into()
}

pub(super) struct CrumbMenuSnapshot {
    source: std::sync::Arc<Vec<Entry>>,
    items: Rc<Vec<MenuItem>>,
}

pub(super) fn crumb_menu(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let folder = state.crumb_menu.clone().unwrap_or_default();
    let items = match state.model.subfolders(&folder) {
        Subfolders::Loading => Rc::new(vec![
            MenuItem::new(Id::str("picker/crumb/loading"), cx.msg(Msg::PICKER_LOADING)).disabled(),
        ]),
        Subfolders::Failed => Rc::new(vec![
            MenuItem::new(Id::str("picker/crumb/failed"), cx.msg(Msg::PICKER_FAILED)).disabled(),
        ]),
        Subfolders::Ready(folders) if folders.is_empty() => Rc::new(vec![
            MenuItem::new(Id::str("picker/crumb/empty"), cx.msg(Msg::PICKER_EMPTY)).disabled(),
        ]),
        Subfolders::Ready(folders) => {
            let mut cached = context.runtime.crumb_items.borrow_mut();
            if let Some(snapshot) = cached.as_ref()
                && std::sync::Arc::ptr_eq(&snapshot.source, &folders)
            {
                Rc::clone(&snapshot.items)
            } else {
                let items = Rc::new(
                    folders
                        .iter()
                        .map(|entry| {
                            MenuItem::new(ids::crumb_item_id(&entry.path), entry.name.clone())
                                .with_icon(icons::menu_mark("folder"))
                        })
                        .collect(),
                );
                *cached = Some(CrumbMenuSnapshot {
                    source: folders,
                    items: Rc::clone(&items),
                });
                items
            }
        }
    };
    let anchor = cx
        .use_signal(crumb_anchor_id(&folder), ElementRef::new)
        .get();
    let popup_ref = cx
        .use_signal(crumb_anchor_id(&folder).with("menu"), ElementRef::new)
        .get();
    let select = context.clone_handle();
    let dismiss = context.clone_handle();
    Menu::from_shared(&anchor, items)
        .virtualize_fixed_rows(28.0, 2.0, 4.0)
        .key(("picker/crumb-menu", folder))
        .bind(&popup_ref)
        .entry_focus(state.crumb_menu_entry)
        .presentation(Presentation::Platform)
        .min_menu_width(240.0)
        .max_menu_height(menu_available_height(context))
        .surface_class(crate::style::MENU)
        .entry_class(crate::style::MENU_ROW)
        .on_select(move |selection| select.activate(selection.id))
        .on_close(move |_| dismiss.dismiss(ids::crumb_menu_id()))
        .into()
}

pub(super) fn choice_menu(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    index: usize,
) -> View {
    let mut items = Vec::new();
    if let Some(choice) = state.choices.get(index)
        && let ChoiceKind::Select(options) = &choice.kind
    {
        for option in options {
            items.push(
                MenuItem::new(
                    ids::choice_item_id(index, &option.value),
                    option.label.clone(),
                )
                .radio(
                    ids::choice_menu_id(index),
                    state
                        .choice_values
                        .get(index)
                        .is_some_and(|value| value == &option.value),
                ),
            );
        }
    }
    let anchor = cx
        .use_signal(choice_anchor_id(index), ElementRef::new)
        .get();
    let select = context.clone_handle();
    let dismiss = context.clone_handle();
    Menu::new(&anchor, items)
        .key(ids::choice_menu_id(index))
        .presentation(Presentation::Platform)
        .min_menu_width(228.0)
        .max_menu_height(menu_available_height(context))
        .surface_class(crate::style::MENU)
        .entry_class(crate::style::MENU_ROW)
        .on_select(move |selection| select.activate(selection.id))
        .on_close(move |_| dismiss.dismiss(ids::choice_menu_id(index)))
        .into()
}

pub(super) fn drop_menu(context: &Context, cx: &mut Cx<'_>, at: Point) -> View {
    let mut items = Vec::new();
    for (message, effect) in [
        (Msg::PICKER_MOVE_HERE, DropEffect::Move),
        (Msg::PICKER_COPY_HERE, DropEffect::Copy),
        (Msg::PICKER_LINK_HERE, DropEffect::Link),
    ] {
        items.push(MenuItem::new(
            ids::drop_menu_item_id(effect),
            cx.msg(message),
        ));
    }
    items.push(MenuItem::new(
        ids::drop_menu_cancel_id(),
        cx.msg(Msg::PICKER_CANCEL),
    ));
    let select = context.clone_handle();
    let dismiss = context.clone_handle();
    Menu::new(at, items)
        .key(ids::drop_menu_id())
        .presentation(Presentation::Platform)
        .min_menu_width(228.0)
        .max_menu_height(menu_available_height(context))
        .surface_class(crate::style::MENU)
        .entry_class(crate::style::MENU_ROW)
        .on_select(move |selection| select.activate(selection.id))
        .on_close(move |_| dismiss.dismiss(ids::drop_menu_id()))
        .into()
}

/// File commands remain owned by Picker; navigation belongs to the generic menu.
pub(super) fn context_menu_views(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
) -> Vec<View> {
    let Some((owner, target)) = state
        .menu_open
        .as_ref()
        .map(|open| (open.owner, open.target.clone()))
    else {
        return Vec::new();
    };
    let items = context_menu_items(state, cx, &target);
    let select = context.clone_handle();
    let dismiss = context.clone_handle();
    vec![
        Menu::new(state.menu_point, items)
            .key(("picker/context-menu", owner, state.menu_epoch))
            .presentation(Presentation::Platform)
            .min_menu_width(MENU_WIDTH)
            .max_menu_height(menu_available_height(context))
            .surface_class(crate::style::MENU)
            .entry_class(crate::style::MENU_ROW)
            .strip_class(crate::style::MENU_STRIP)
            .compact_class(crate::style::MENU_CELL)
            .on_select(move |selection| select.activate_menu(owner, selection.id))
            .on_close(move |_| dismiss.close_menu(owner))
            .into(),
    ]
}
