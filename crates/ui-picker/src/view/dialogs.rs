use super::prelude::*;
use super::*;

fn window_panel(
    context: &Context,
    id: Id,
    title: String,
    body: View,
    actions: Vec<View>,
    modal: bool,
) -> View {
    let dismiss = context.clone_handle();
    let mut popup = Dialog::new(title)
        .key(id)
        .node_id(id)
        .class(crate::style::MODAL)
        .min_width(360.0)
        .presentation(Presentation::Window)
        .modal(modal)
        .child(body)
        .on_close(move |_reason| {
            dismiss.dismiss(id);
        });
    for action in actions {
        popup = popup.slot(Dialog::ACTIONS, action);
    }
    let keyboard = context.clone_handle();
    popup = popup
        .window_shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), crate::OPEN)
        .window_shortcut(KeyChord::new(Key::Escape, Modifiers::NONE), crate::CANCEL)
        .on(EventKind::Shortcut, move |event| {
            if let Some(shortcut) = event.shortcut {
                keyboard.shortcut(shortcut, event.modifiers);
            }
        });
    popup.into()
}

pub(super) fn overwrite_panel(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let name = state
        .overwrite_confirm
        .as_ref()
        .map(|(_, name)| name.clone())
        .unwrap_or_default();
    let args = [("name", TranslationArg::Str(name.as_str()))];
    let message = cx.msg_args(Msg::PICKER_OVERWRITE, &args);
    window_panel(
        context,
        ids::overwrite_id(),
        cx.msg(Msg::PICKER_REPLACE),
        ui_core::text(message).into(),
        vec![
            pack_button(
                context,
                cx,
                ids::overwrite_cancel_id(),
                cx.msg(Msg::PICKER_CANCEL),
                false,
                false,
            ),
            pack_button(
                context,
                cx,
                ids::overwrite_replace_id(),
                cx.msg(Msg::PICKER_REPLACE),
                false,
                true,
            ),
        ],
        true,
    )
}

pub(super) fn failures_panel(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let Some(failures) = state.failures.as_ref() else {
        return View::column().into();
    };
    let args = [("count", TranslationArg::Number(failures.items.len() as f64))];
    let title = cx.msg_args(Msg::PICKER_OPERATION_FAILED, &args);
    let mut rows: Vec<View> = Vec::new();
    for (path, error) in &failures.items {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let reason = operation_error_text(cx, error);
        let args = [
            ("name", TranslationArg::Str(name.as_str())),
            ("reason", TranslationArg::Str(reason.as_str())),
        ];
        rows.push(
            ui_core::text(cx.msg_args(Msg::PICKER_FAILURE_ITEM, &args))
                .class(crate::style::MODAL_BODY)
                .line_clamp(2)
                .max_width(328.0)
                .into(),
        );
    }
    let list = View::column().width(328.0).gap(6.0).children(rows);
    let body = Scroll::vertical()
        .width(328.0)
        .max_height(dialog_scroll_available_height(context))
        .child(list);
    window_panel(
        context,
        ids::failures_id(),
        title,
        body.into(),
        vec![pack_button(
            context,
            cx,
            ids::failures_close_id(),
            cx.msg(Msg::PICKER_CLOSE),
            false,
            true,
        )],
        false,
    )
}

pub(super) fn operation_error_text(cx: &Cx<'_>, error: &ui_platform::OpError) -> String {
    use ui_platform::OpError;
    let message = match error {
        OpError::NotFound => Msg::PICKER_ERROR_NOT_FOUND,
        OpError::PermissionDenied => Msg::PICKER_ERROR_DENIED,
        OpError::ReadOnly => Msg::PICKER_ERROR_READ_ONLY,
        OpError::AlreadyExists => Msg::PICKER_ERROR_EXISTS,
        OpError::AlreadyThere => Msg::PICKER_ERROR_ALREADY_THERE,
        OpError::CrossDevice => Msg::PICKER_ERROR_CROSS_DEVICE,
        OpError::Recursive => Msg::PICKER_ERROR_RECURSIVE,
        OpError::Unsupported => Msg::PICKER_ERROR_UNSUPPORTED,
        OpError::Io(_) => Msg::PICKER_ERROR_OTHER,
    };
    cx.msg(message)
}

/// The files a question names, one card each: the whole path with its middle cut, so a
/// batch in several folders stays readable.
pub(super) fn ask_path_list(
    context: &Context,
    cx: &mut Cx<'_>,
    id: Id,
    paths: &[std::path::PathBuf],
) -> View {
    let mut sorted = paths.to_vec();
    crate::sort_paths(&mut sorted);
    let card_width = 328.0;
    let label_width = (card_width - 2.0 * JOB_CARD_INSET).max(20.0);
    let mut cards: Vec<View> = Vec::new();
    for (index, path) in sorted.iter().enumerate() {
        cards.push(job_card(
            cx,
            id.with(("file", index)),
            path,
            false,
            card_width,
            label_width,
        ));
    }
    let list = View::column()
        .width(card_width)
        .gap(JOB_CARD_GAP)
        .children(cards);
    Scroll::vertical()
        .width(card_width)
        .max_height(dialog_scroll_available_height(context))
        .child(list)
        .into()
}

pub(super) fn delete_panel(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let Some(paths) = state.delete_ask.as_ref() else {
        return View::column().into();
    };
    let args = [("count", TranslationArg::Number(paths.len() as f64))];
    let message = cx.msg_args(Msg::PICKER_DELETE_CONFIRM, &args);
    let mut body: Vec<View> = vec![
        ui_core::text(message)
            .class(crate::style::MODAL_BODY)
            .max_width(328.0)
            .line_clamp(3)
            .into(),
    ];
    body.push(ask_path_list(context, cx, ids::delete_ask_id(), paths));
    window_panel(
        context,
        ids::delete_ask_id(),
        cx.tr("picker-delete").to_string(),
        View::column().gap(8.0).children(body).into(),
        vec![
            pack_button(
                context,
                cx,
                ids::delete_cancel_id(),
                cx.msg(Msg::PICKER_CANCEL),
                false,
                false,
            ),
            pack_button(
                context,
                cx,
                ids::delete_confirm_id(),
                cx.tr("picker-delete").to_string(),
                false,
                true,
            ),
        ],
        true,
    )
}

pub(super) fn conflict_panel(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let Some(ask) = state.conflict.clone() else {
        return View::column().into();
    };
    let name = ask
        .conflict
        .destination
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| ask.conflict.destination.display().to_string());
    let args = [("name", TranslationArg::Str(name.as_str()))];
    let mut body: Vec<View> = vec![
        ui_core::text(cx.msg_args(Msg::PICKER_CONFLICT, &args))
            .class(crate::style::MODAL_BODY)
            .max_width(336.0)
            .line_clamp(3)
            .into(),
    ];
    if let Some(rename) = &ask.rename {
        let runtime = Rc::clone(&context.runtime);
        let revision = context.revision.clone();
        let editor = field_editor(cx, ids::conflict_name_id(), rename);
        let label = cx.tr("picker-conflict-new-name");
        let input = Field::new(label.clone(), move |control| {
            control.apply(
                TextField::new(editor.clone())
                    .node_id(ids::conflict_name_id())
                    .accessible_name(label.clone())
                    .class(crate::style::FIELD)
                    .class(crate::style::RENAME_FIELD)
                    .on(EventKind::Click, |event| event.stop())
                    .width(220.0)
                    .height(32.0)
                    .on_input({
                        let runtime = Rc::clone(&runtime);
                        let revision = revision.clone();
                        move |text| {
                            let _ = runtime
                                .state
                                .borrow_mut()
                                .changed(ids::conflict_name_id(), Change::Text(text));
                            revision.update(|value| *value = value.wrapping_add(1));
                        }
                    })
                    .shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), crate::OPEN)
                    .on(EventKind::Shortcut, {
                        let runtime = Rc::clone(&runtime);
                        let revision = revision.clone();
                        move |event| {
                            let Some(shortcut) = event.shortcut else {
                                return;
                            };
                            event.stop();
                            let outcome = runtime
                                .state
                                .borrow_mut()
                                .field_command(ids::conflict_name_id(), shortcut);
                            revision.update(|value| *value = value.wrapping_add(1));
                            if let Some(outcome) = outcome {
                                runtime.finish(outcome);
                            }
                        }
                    }),
            )
        });
        body.push(
            View::row()
                .gap(GAP)
                .cross_align(0.0)
                .cross_pos(1.0)
                .child(input)
                .child(pack_button(
                    context,
                    cx,
                    ids::conflict_rename_ok_id(),
                    cx.msg(Msg::PICKER_RENAME),
                    false,
                    true,
                ))
                .into(),
        );
    } else {
        let checked = ask.apply_all;
        let context_handle = context.clone_handle();
        let identity = Rc::clone(&ask.identity);
        let label = cx.msg(Msg::PICKER_CONFLICT_APPLY_ALL);
        body.push(
            Checkbox::controlled(
                if checked {
                    CheckState::Checked
                } else {
                    CheckState::Unchecked
                },
                move |request| context_handle.set_conflict_apply_all(&identity, request),
            )
            .accessible_name(label.clone())
            .node_id(ids::conflict_apply_all_id())
            .class(crate::style::CHECK_ROW)
            .role(Role::CHECKBOX)
            .height(28.0)
            .gap(6.0)
            .cross_align(0.0)
            .cross_pos(0.5)
            .child(
                ui_core::text(label)
                    .class(crate::style::MODAL_BODY)
                    .class(crate::style::LABEL),
            )
            .into(),
        );
    }
    body.push(
        View::row()
            .gap(GAP)
            .cross_align(0.0)
            .children(vec![
                pack_button(
                    context,
                    cx,
                    ids::conflict_replace_id(),
                    cx.msg(Msg::PICKER_CONFLICT_REPLACE),
                    false,
                    false,
                ),
                pack_button(
                    context,
                    cx,
                    ids::conflict_skip_id(),
                    cx.msg(Msg::PICKER_CONFLICT_SKIP),
                    false,
                    false,
                ),
                pack_button(
                    context,
                    cx,
                    ids::conflict_keep_both_id(),
                    cx.msg(Msg::PICKER_CONFLICT_KEEP_BOTH),
                    false,
                    false,
                ),
            ])
            .into(),
    );
    body.push(
        View::row()
            .gap(GAP)
            .cross_align(0.0)
            .children(vec![
                pack_button(
                    context,
                    cx,
                    ids::conflict_rename_id(),
                    cx.msg(Msg::PICKER_CONFLICT_RENAME),
                    ask.rename.is_some(),
                    false,
                ),
                pack_button(
                    context,
                    cx,
                    ids::conflict_cancel_id(),
                    cx.msg(Msg::PICKER_CANCEL),
                    false,
                    false,
                ),
            ])
            .into(),
    );
    window_panel(
        context,
        ids::conflict_id(),
        cx.msg(Msg::PICKER_CONFLICT_TITLE),
        View::column().gap(10.0).children(body).into(),
        Vec::new(),
        true,
    )
}

pub(super) fn undo_panel(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let Some(paths) = state.undo_ask.as_ref() else {
        return View::column().into();
    };
    let args = [("count", TranslationArg::Number(paths.len() as f64))];
    let message = cx.msg_args(Msg::PICKER_UNDO_COPY_CONFIRM, &args);
    let mut body: Vec<View> = vec![
        ui_core::text(message)
            .class(crate::style::MODAL_BODY)
            .max_width(328.0)
            .line_clamp(3)
            .into(),
    ];
    body.push(ask_path_list(context, cx, ids::undo_ask_id(), paths));
    window_panel(
        context,
        ids::undo_ask_id(),
        cx.tr("picker-undo").to_string(),
        View::column().gap(8.0).children(body).into(),
        vec![
            pack_button(
                context,
                cx,
                ids::undo_cancel_id(),
                cx.msg(Msg::PICKER_CANCEL),
                false,
                false,
            ),
            pack_button(
                context,
                cx,
                ids::undo_confirm_id(),
                cx.tr("picker-undo").to_string(),
                false,
                true,
            ),
        ],
        true,
    )
}

pub(super) fn properties_panel(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
) -> View {
    let Some(properties) = state.properties.as_ref() else {
        return View::column().into();
    };
    let heading = match &properties.name {
        Some(name) => name.clone(),
        None => {
            let args = [("count", TranslationArg::Number(properties.count as f64))];
            cx.msg_args(Msg::PICKER_PROPERTIES_ITEMS, &args)
        }
    };
    let mut rows: Vec<View> = vec![
        ui_core::text(heading)
            .class(crate::style::MODAL_BODY)
            .width(300.0)
            .line_clamp(2)
            .into(),
    ];
    if properties.name.is_some() {
        let kind = if properties.folder {
            cx.msg(Msg::PICKER_PROPERTIES_TYPE_FOLDER)
        } else if let Some(extension) = &properties.extension {
            let args = [("ext", TranslationArg::Str(extension.as_str()))];
            cx.msg_args(Msg::PICKER_PROPERTIES_TYPE_EXTENSION, &args)
        } else {
            cx.msg(Msg::PICKER_PROPERTIES_TYPE_FILE)
        };
        rows.push(fact_row(
            Id::str("picker/properties/type"),
            cx.msg(Msg::PICKER_PROPERTIES_TYPE),
            kind,
        ));
    }
    rows.push(fact_row(
        Id::str("picker/properties/location"),
        cx.msg(Msg::PICKER_PROPERTIES_LOCATION),
        properties.location.display().to_string(),
    ));
    if let Some(size) = properties.size {
        rows.push(fact_row(
            Id::str("picker/properties/size"),
            cx.msg(Msg::PICKER_PROPERTIES_SIZE),
            format_size(size),
        ));
    }
    if let Some(modified) = properties.modified {
        rows.push(fact_row(
            Id::str("picker/properties/modified"),
            cx.msg(Msg::PICKER_PROPERTIES_MODIFIED),
            modified_label(Some(modified)),
        ));
    }
    window_panel(
        context,
        ids::properties_id(),
        cx.msg(Msg::PICKER_PROPERTIES),
        View::column().gap(6.0).children(rows).into(),
        vec![pack_button(
            context,
            cx,
            ids::properties_close_id(),
            cx.msg(Msg::PICKER_CLOSE),
            false,
            true,
        )],
        false,
    )
}

pub(super) fn fact_row(id: Id, label: String, value: String) -> View {
    View::row()
        .node_id(id)
        .gap(GAP)
        .cross_align(0.0)
        .child(ui_core::text(label).class(crate::style::META).width(84.0))
        .child(
            ui_core::text(value)
                .class(crate::style::MODAL_BODY)
                .max_width(240.0)
                .line_clamp(3),
        )
        .into()
}

pub(super) fn transfer_panel(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let Some(ask) = state.transfer.as_ref() else {
        return View::column().into();
    };
    let folder = ask.folder.clone();
    let effect = ask.effect;
    let inner = 328.0;
    let mut rows: Vec<View> = Vec::new();
    if folder.parent().is_some() {
        rows.push(transfer_row(
            context,
            ids::transfer_up_id(),
            icons::file_mark(FileKind::Folder),
            cx.msg(Msg::PICKER_UP),
            inner,
        ));
    }
    // A shortcut that names a folder inside this one is already a row of the listing, so
    // only the ones leading elsewhere are drawn.
    let outside = |path: &Path| path != folder && !path.starts_with(&folder);
    for place in &state.places {
        if outside(&place.path) {
            rows.push(transfer_row(
                context,
                ids::transfer_place_id(&place.path),
                icons::place_mark(place.kind),
                cx.tr(translation(icons::place_label(place.kind)))
                    .to_string(),
                inner,
            ));
        }
    }
    for place in &state.extra_places {
        if outside(&place.path) {
            rows.push(transfer_row(
                context,
                ids::transfer_extra_place_id(&place.path),
                icons::file_mark(FileKind::Folder),
                place.label.clone(),
                inner,
            ));
        }
    }
    for device in &state.devices {
        if outside(&device.path) {
            let label = device
                .label
                .clone()
                .unwrap_or_else(|| cx.msg(Msg::PICKER_DEVICE_ROOT));
            rows.push(transfer_row(
                context,
                ids::transfer_device_id(&device.path),
                icons::device_mark(),
                label,
                inner,
            ));
        }
    }
    match state.model.subfolders(&folder) {
        Subfolders::Loading => rows.push(transfer_message(cx.msg(Msg::PICKER_LOADING), inner)),
        Subfolders::Failed => rows.push(transfer_message(cx.msg(Msg::PICKER_FAILED), inner)),
        Subfolders::Ready(folders) if folders.is_empty() => {
            rows.push(transfer_message(cx.msg(Msg::PICKER_EMPTY), inner))
        }
        Subfolders::Ready(folders) => {
            for entry in folders.iter() {
                rows.push(transfer_row(
                    context,
                    ids::transfer_folder_id(&entry.path),
                    icons::file_mark(FileKind::Folder),
                    entry.name.clone(),
                    inner,
                ));
            }
        }
    }
    let list = View::column().width(inner).gap(2.0).children(rows);
    let scroll = Scroll::vertical()
        .width(inner)
        .max_height(dialog_scroll_available_height(context))
        .child(list);
    let location = ui_core::text(folder.display().to_string())
        .class(crate::style::CAPTION)
        .max_width(inner)
        .line_clamp(2);
    let accept = match effect {
        DropEffect::Move => Msg::PICKER_MOVE_HERE,
        DropEffect::Copy => Msg::PICKER_COPY_HERE,
        DropEffect::Link => Msg::PICKER_LINK_HERE,
    };
    window_panel(
        context,
        ids::transfer_id(),
        cx.tr("picker-transfer").to_string(),
        View::column()
            .width(inner)
            .gap(10.0)
            .child(location)
            .child(scroll)
            .into(),
        vec![
            pack_button(
                context,
                cx,
                ids::transfer_cancel_id(),
                cx.msg(Msg::PICKER_CANCEL),
                false,
                false,
            ),
            pack_button(
                context,
                cx,
                ids::transfer_accept_id(),
                cx.msg(accept),
                false,
                true,
            ),
        ],
        true,
    )
}

pub(super) fn transfer_row(
    context: &Context,
    id: Id,
    mark: IconSource,
    label: String,
    width: f32,
) -> View {
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    Pressable::new()
        .node_id(id)
        .class(crate::style::TRANSFER_ROW)
        .role(Role::MENU_ITEM)
        .focusability(Focusability::None)
        .width(width)
        .cross_pos(0.5)
        .on_click(move || {
            let outcome = runtime.state.borrow_mut().changed(id, Change::Activated);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
        })
        .child(icon_view(mark, MARK_SIZE, None))
        .child(ui_core::text(label).class(crate::style::LABEL))
        .into()
}

pub(super) fn transfer_message(text: String, width: f32) -> View {
    View::row()
        .width(width)
        .height(28.0)
        .padding(Insets::new(8.0, 0.0, 8.0, 0.0))
        .child(
            ui_core::text(text)
                .class(crate::style::CAPTION)
                .class(crate::style::LABEL),
        )
        .into()
}

/// The files the band above the footer lists, and the one being worked on.
///
/// A running job names its own batch; a `SaveFiles` request names the paths it will write
/// under the folder on screen. Both are sorted the same way, so one batch reads in one order
/// wherever the dialog shows it.
pub(super) fn job_items(state: &PickerState) -> (Vec<PathBuf>, Option<PathBuf>) {
    if let Some(running) = &state.running {
        if running.items.is_empty() {
            // A job the dialog did not start names only its current file.
            return match &running.current {
                Some(current) => (vec![current.clone()], Some(current.clone())),
                None => (Vec::new(), None),
            };
        }
        return (running.items.clone(), running.current.clone());
    }
    if state.model.mode() == Mode::SaveFiles {
        let folder = state.model.path();
        let mut paths: Vec<PathBuf> = state
            .model
            .save_names()
            .iter()
            .map(|name| folder.join(name))
            .collect();
        crate::sort_paths(&mut paths);
        return (paths, None);
    }
    (Vec::new(), None)
}

/// The band's height for its list: its inset and the cards it shows, capped so a long batch
/// scrolls instead of taking the list's room.
pub(super) fn job_band_height(count: usize) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let visible = count.min(JOB_VISIBLE_CARDS);
    2.0 * JOB_BAND_PADDING
        + visible as f32 * JOB_CARD_HEIGHT
        + visible.saturating_sub(1) as f32 * JOB_CARD_GAP
}

/// The cards above the footer: one per file, the current one lifted, scrolling inside the
/// band's own height.
///
/// A card is one fixed height, so the window steps by its pitch and a thousand names cost
/// the handful of cards the viewport shows.
#[allow(clippy::too_many_arguments)]
pub(super) fn job_band(
    state: &PickerState,
    cx: &Cx<'_>,
    paths: &[PathBuf],
    current: Option<&Path>,
    width: f32,
    height: f32,
) -> View {
    let pack = state.pack;
    let band = ids::job_band_id();
    let offset = cx.scroll_of(band).map(|geom| geom.offset_y).unwrap_or(0.0);
    let first = ((offset / JOB_CARD_PITCH).floor() as usize).saturating_sub(1);
    let last = (first + JOB_VISIBLE_CARDS + 3).min(paths.len());
    // The bar floats over the trailing 4 dp, so the card stops short of it.
    let card_width = (width - 2.0 * JOB_BAND_PADDING - 12.0).max(40.0);
    let label_width = (card_width - 2.0 * JOB_CARD_INSET).max(20.0);
    let mut cards: Vec<View> = Vec::new();
    if first > 0 {
        cards.push(spacer(
            band.with("above"),
            card_width,
            first as f32 * JOB_CARD_PITCH,
        ));
    }
    for index in first..last {
        let path = &paths[index];
        cards.push(job_card(
            cx,
            ids::job_card_id(index),
            path,
            current == Some(path.as_path()),
            card_width,
            label_width,
        ));
    }
    if last < paths.len() {
        cards.push(spacer(
            band.with("below"),
            card_width,
            (paths.len() - last) as f32 * JOB_CARD_PITCH,
        ));
    }
    let list = View::column()
        .width(width)
        .padding(Insets::all(JOB_BAND_PADDING))
        .gap(JOB_CARD_GAP)
        .children(cards);
    View::stack()
        .relative()
        .width(width)
        .height(height)
        .child(
            Scroll::vertical()
                .node_id(band)
                .width(width)
                .height(height)
                .child(list),
        )
        .child(Scrollbar::vertical(band).conf(scrollbar_conf(pack)))
        .into()
}

/// One file in a list: its whole path on a card, lifted while the job works on it.
pub(super) fn job_card(
    cx: &Cx<'_>,
    id: Id,
    path: &Path,
    current: bool,
    card_width: f32,
    label_width: f32,
) -> View {
    let mut card = View::row()
        .node_id(id)
        .class(crate::style::JOB_CARD)
        .width(card_width)
        .cross_pos(0.5)
        .child(
            ui_core::text(path_line(path, cx, label_width))
                .class(crate::style::JOB_PATH)
                .width(label_width),
        );
    if current {
        card = card.class(crate::style::CURRENT);
    }
    card.into()
}
