use super::prelude::*;
use super::*;

pub(super) fn toolbar(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    width: f32,
) -> View {
    let crumb_width = (width - 2.0 * PADDING - 4.0 * ICON_BUTTON - 4.0 * GAP).max(80.0);
    let up = icon_button(
        context,
        ids::up_id(),
        "arrow_upward",
        cx.tr("picker-up"),
        None,
        None,
    );
    let view = icon_button(
        context,
        ids::view_id(),
        match state.layout {
            Layout::Rows => "grid_view",
            Layout::Grid => "view_list",
        },
        cx.tr(match state.layout {
            Layout::Rows => "picker-view-grid",
            Layout::Grid => "picker-view-list",
        }),
        None,
        None,
    );
    let hidden_action = context.clone_handle();
    let hidden = ToggleButton::controlled("", state.model.show_hidden(), move |request| {
        hidden_action.set_show_hidden(request)
    })
    .accessible_name(cx.tr("picker-show-hidden"))
    .node_id(ids::hidden_id())
    .class(crate::style::ICON_BUTTON)
    .child(
        Icon::glyph(
            if state.model.show_hidden() {
                "visibility"
            } else {
                "visibility_off"
            },
            IconSet::Outlined,
        )
        .size(20.0)
        .view(),
    );
    let search_region = cx
        .use_signal(Id::str("picker/search-region"), ElementRef::new)
        .get();
    let search: View = icon_button(
        context,
        ids::search_button_id(),
        if state.search.is_some() {
            "close"
        } else {
            "search"
        },
        cx.tr(if state.search.is_some() {
            "picker-close-search"
        } else {
            "picker-search"
        }),
        Some(state.search.is_some()),
        Some(&search_region),
    );
    let address = if let Some(entry) = state.path_entry.as_ref() {
        let reference = field_error_reference(cx, ids::path_entry_id());
        text_field(
            context,
            cx,
            ids::path_entry_id(),
            &entry.text,
            crumb_width,
            cx.tr("picker-path").as_str(),
            cx.tr("picker-path").as_str(),
        )
        .invalid(entry.error)
        .described_by(if entry.error {
            vec![reference]
        } else {
            Vec::new()
        })
        .into()
    } else if let Some(text) = state.search.as_ref().map(|search| search.query.clone()) {
        text_field(
            context,
            cx,
            ids::search_id(),
            &text,
            crumb_width,
            cx.tr("picker-search").as_str(),
            cx.tr("picker-search").as_str(),
        )
        .into()
    } else {
        breadcrumb(context, state, cx, crumb_width)
    };
    View::row()
        .node_id(Id::str(TOOLBAR))
        .class(crate::style::TOOLBAR)
        .cross_pos(0.5)
        .child(up)
        .child(address)
        .child(search)
        .child(view)
        .child(hidden)
        .into()
}

pub(super) fn breadcrumb(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    width: f32,
) -> View {
    let path = state.model.path().to_path_buf();
    let field_height = CRUMB_HEIGHT + 2.0 * CRUMB_INSET;
    let segments: Vec<&Path> = path.ancestors().collect();
    let mut crumbs: Vec<View> = Vec::new();
    for (index, segment) in segments.iter().rev().copied().enumerate() {
        let id = ids::crumb_id(segment);
        let label = ids::crumb_label(segment);
        let last = index + 1 == segments.len();
        // The last crumb shows an arrow only when its folder has somewhere to go; every
        // crumb before it is proved to have a child by the next one.
        let arrow = !last || state.crumb_has_children(segment);
        let runtime = Rc::clone(&context.runtime);
        let revision = context.revision.clone();
        let activate = move || {
            let outcome = runtime.state.borrow_mut().changed(id, Change::Activated);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
        };
        let label_button: View = if last {
            breadcrumb_target(
                Pressable::new()
                    .accessible_name(label.clone())
                    .focusability(Focusability::None)
                    .on_click(activate)
                    .child(ui_core::text(label).class(crate::style::CAPTION).nowrap()),
                context,
                id,
                arrow,
            )
            .into()
        } else {
            breadcrumb_target(Link::new(label).on_click(activate), context, id, arrow).into()
        };
        let mut halves: Vec<View> = vec![label_button];
        let arrow_id = ids::crumb_arrow_id(segment);
        let open = state.crumb_menu.as_deref() == Some(segment);
        if arrow {
            let runtime = Rc::clone(&context.runtime);
            let revision = context.revision.clone();
            let target = segment.to_path_buf();
            let anchor = cx
                .use_signal(crumb_anchor_id(segment), ElementRef::new)
                .get();
            let popup_ref = cx
                .use_signal(crumb_anchor_id(segment).with("menu"), ElementRef::new)
                .get();
            let arrow = MenuButton::new(ids::crumb_label(segment), open, move |entry| {
                let mut state = runtime.state.borrow_mut();
                state.crumb_menu = match entry {
                    Some(entry) => {
                        state.crumb_menu_entry = entry;
                        Some(target.clone())
                    }
                    None => None,
                };
                state.dirty = true;
                drop(state);
                revision.update(|value| *value = value.wrapping_add(1));
            })
            .node_id(arrow_id)
            .bind(&anchor)
            .controls(&popup_ref)
            .class(crate::style::CRUMB_ARROW)
            .width(CRUMB_ARROW)
            .height(CRUMB_HEIGHT)
            .padding(Insets::new(3.0, 0.0, 3.0, 0.0))
            .cross_align(0.0)
            .cross_pos(0.5)
            .slot(
                MenuButton::CONTENT,
                icon_view(icons::crumb_arrow(open), ARROW_SIZE, None),
            );
            halves.push(arrow.into());
        }
        let capsule = id.with("capsule");
        crumbs.push(
            View::row()
                .node_id(capsule)
                .class(crate::style::CRUMB_CAPSULE)
                .size(SizeClass {
                    width: AxisSize::hug(0.0, f32::INFINITY),
                    height: AxisSize::fixed(CRUMB_HEIGHT),
                    grow_x: Grow::No,
                    grow_y: Grow::No,
                })
                .margin(Insets::new(1.0, 0.0, 1.0, 0.0))
                .cross_align(0.0)
                .cross_pos(0.5)
                .children(halves)
                .into(),
        );
    }
    let rest = {
        let runtime = Rc::clone(&context.runtime);
        let revision = context.revision.clone();
        Pressable::new()
            .node_id(ids::crumb_space_id())
            .class(crate::style::CRUMB_SPACE)
            .focusability(Focusability::None)
            .size(SizeClass {
                width: AxisSize::fill(0.0, f32::INFINITY),
                height: AxisSize::fixed(CRUMB_HEIGHT),
                grow_x: Grow::Yes,
                grow_y: Grow::No,
            })
            .on_click(move || {
                let outcome = runtime
                    .state
                    .borrow_mut()
                    .changed(ids::crumb_space_id(), Change::Activated);
                revision.update(|value| *value = value.wrapping_add(1));
                if let Some(outcome) = outcome {
                    runtime.finish(outcome);
                }
            })
    };
    // The trail hugs its capsules; the content row is at least as wide as the field so the
    // empty space after the last crumb stays a press target, and grows past it for a long
    // path.
    let trail = View::row()
        .size(SizeClass {
            width: AxisSize::hug(0.0, f32::INFINITY),
            height: AxisSize::hug(0.0, f32::INFINITY),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .cross_align(0.0)
        .cross_pos(0.5)
        .children(crumbs);
    let content = View::row()
        .size(SizeClass {
            width: AxisSize::hug(width, f32::INFINITY),
            height: AxisSize::hug(0.0, f32::INFINITY),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .padding(Insets::all(CRUMB_INSET))
        .cross_align(0.0)
        .cross_pos(0.5)
        .child(trail)
        .child(rest);
    View::stack()
        .class(crate::style::CRUMB_FIELD)
        .relative()
        .width(width)
        .height(field_height)
        .child(
            Scroll::horizontal()
                .node_id(Id::str("picker/crumbs"))
                .size(SizeClass {
                    width: AxisSize::fill(0.0, 0.0),
                    height: AxisSize::fixed(field_height),
                    grow_x: Grow::No,
                    grow_y: Grow::No,
                })
                .child(content),
        )
        .into()
}

fn breadcrumb_target<T: NodeElement + Interactive + Styled>(
    target: T,
    context: &Context,
    id: Id,
    arrow: bool,
) -> T {
    let target = target
        .node_id(id)
        .class(crate::style::CRUMB)
        .size(SizeClass {
            width: AxisSize::hug(0.0, f32::INFINITY),
            height: AxisSize::fixed(CRUMB_HEIGHT),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .padding(Insets::new(6.0, 0.0, 6.0, 0.0))
        .accept_drop([uri_list::MIME]);
    let target = if arrow {
        target.class(crate::style::HAS_ARROW)
    } else {
        target
    };
    drop_events(target, context, id)
}

pub(super) fn footer(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    width: f32,
) -> View {
    let accept = state.model.accept_enabled();
    let mode = state.model.mode();
    let cancel_label = state
        .cancel_label
        .clone()
        .unwrap_or_else(|| cx.msg(Msg::PICKER_CANCEL));
    let accept_label = state.accept_label.clone().unwrap_or_else(|| match mode {
        Mode::SaveFile | Mode::SaveFiles => cx.msg(Msg::PICKER_SAVE),
        Mode::SelectFolder => cx.msg(Msg::PICKER_SELECT_FOLDER),
        Mode::SelectFolders => cx.msg(Msg::PICKER_SELECT_FOLDERS),
        _ => cx.msg(Msg::PICKER_OPEN),
    });
    let mut left: Vec<View> = Vec::new();
    // The in-place field's refusal sits beside it, in the footer's own words.
    if let Some(error) = state.rename.as_ref().and_then(|field| field.error.clone()) {
        let message = match error {
            RenameError::Invalid => cx.msg(Msg::PICKER_RENAME_INVALID),
            RenameError::Taken(name) => {
                let args = [("name", TranslationArg::Str(name.as_str()))];
                cx.msg_args(Msg::PICKER_RENAME_TAKEN, &args)
            }
        };
        let reference = field_error_reference(cx, ids::rename_id());
        left.push(
            ui_core::text(message.clone())
                .bind(&reference)
                .accessible_name(message)
                .class(crate::style::CAPTION)
                .into(),
        );
    }
    if let Some(running) = state.running.clone() {
        let percent = progress_percent(&running);
        let args = [
            ("done", TranslationArg::Number(running.done as f64)),
            ("total", TranslationArg::Number(running.total as f64)),
            ("percent", TranslationArg::Number(percent as f64)),
        ];
        let message = match running.kind {
            ui_platform::OperationKind::Copy => cx.msg_args(Msg::PICKER_COPYING, &args),
            ui_platform::OperationKind::Move => cx.msg_args(Msg::PICKER_MOVING, &args),
            ui_platform::OperationKind::Link(_) => cx.msg_args(Msg::PICKER_LINKING, &args),
            ui_platform::OperationKind::Delete(_) => cx.msg_args(Msg::PICKER_DELETING, &args),
            ui_platform::OperationKind::Rename => cx.msg(Msg::PICKER_RENAMING),
        };
        let label = ui_core::text(message.clone())
            .class(crate::style::CAPTION)
            .class(crate::style::INK);
        if let Some(fraction) = progress_fraction(&running) {
            left.push(
                View::column()
                    .class("picker-operation-progress")
                    .child(label)
                    .child(ProgressBar::new(message, fraction).class("picker-progress"))
                    .into(),
            );
        } else {
            left.push(label.into());
        }
        if let Some(current) = &running.current {
            let name = current
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| current.display().to_string());
            left.push(
                ui_core::text(name)
                    .class(crate::style::CAPTION)
                    .max_width((width * 0.25).max(80.0))
                    .into(),
            );
        }
    }
    let path_error = state.path_entry.as_ref().is_some_and(|entry| entry.error);
    if path_error {
        let reference = field_error_reference(cx, ids::path_entry_id());
        let message = cx.msg(Msg::PICKER_PATH_FAILED);
        left.push(
            ui_core::text(message.clone())
                .bind(&reference)
                .accessible_name(message)
                .class(crate::style::CAPTION)
                .into(),
        );
    }
    if state.mount_failed {
        left.push(
            ui_core::text(cx.msg(Msg::PICKER_MOUNT_FAILED))
                .class(crate::style::CAPTION)
                .into(),
        );
    }
    match mode {
        Mode::SaveFile | Mode::OpenFile | Mode::SelectFolder => {
            left.push(answer_field(context, state, cx));
        }
        Mode::SaveFiles => {
            let count = state.model.save_names().len();
            let args = [("count", TranslationArg::Number(count as f64))];
            left.push(
                ui_core::text(cx.msg_args(Msg::PICKER_SAVE_FILES, &args))
                    .class(crate::style::CAPTION)
                    .into(),
            );
        }
        _ => {}
    }
    if state.model.filters().is_empty() && !mode.is_save() && !path_error {
        left.push(
            ui_core::text(cx.msg(Msg::PICKER_FILTER_ALL_FILES))
                .class(crate::style::CAPTION)
                .into(),
        );
    }
    let left_slot = View::row()
        .size(SizeClass {
            width: AxisSize::fill(0.0, 0.0),
            height: AxisSize::fixed(34.0),
            grow_x: Grow::Yes,
            grow_y: Grow::No,
        })
        .gap(GAP)
        .cross_align(0.0)
        .cross_pos(0.5)
        .children(left);
    let mut actions: Vec<View> = Vec::new();
    if state.running.is_some() {
        actions.push(icon_button(
            context,
            ids::operation_cancel_id(),
            "close",
            cx.tr("picker-cancel"),
            None,
            None,
        ));
    }
    if !state.choices.is_empty() {
        let options_region = cx
            .use_signal(Id::str("picker/options-region"), ElementRef::new)
            .get();
        actions.push(icon_button(
            context,
            ids::options_id(),
            "tune",
            cx.tr("picker-more-options"),
            Some(state.options_open),
            Some(&options_region),
        ));
    }
    if !state.model.filters().is_empty() {
        actions.push(filter_chip(context, state, cx));
    }
    actions.push(pack_button(
        context,
        cx,
        ids::cancel_id(),
        cancel_label,
        false,
        false,
    ));
    actions.push(pack_button(
        context,
        cx,
        ids::open_id(),
        accept_label,
        !accept,
        true,
    ));
    let actions_slot = View::row()
        .size(SizeClass {
            width: AxisSize::hug(0.0, f32::INFINITY),
            height: AxisSize::hug(0.0, f32::INFINITY),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .justify_content(JustifyContent::End)
        .gap(GAP)
        .cross_align(0.0)
        .cross_pos(0.5)
        .children(actions);
    View::row()
        .node_id(Id::str(FOOTER))
        .class(crate::style::FOOTER)
        .cross_pos(0.5)
        .child(left_slot)
        .child(actions_slot)
        .into()
}
