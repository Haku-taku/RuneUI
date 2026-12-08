use super::prelude::*;
use super::*;
use ui_core::Keyed;

pub(super) fn body(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    width: f32,
    sidebar_width: f32,
    height: f32,
) -> View {
    let mut children: Vec<View> = Vec::new();
    let mut panel_width = width;
    if sidebar_width > 0.0 {
        children.push(sidebar(context, state, cx, sidebar_width, height));
        children.push(
            View::column()
                .class(crate::style::RULE)
                .width(RULE)
                .height(height)
                .into(),
        );
        panel_width = (width - sidebar_width - RULE).max(0.0);
    }
    children.push(panel(context, state, cx, panel_width, height));
    View::row()
        .node_id(Id::str(BODY))
        .width(width)
        .height(height)
        .cross_align(0.0)
        .children(children)
        .into()
}

pub(super) fn sidebar(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    width: f32,
    height: f32,
) -> View {
    let pack = state.pack;
    let places = state.places.clone();
    let extra_places = state.extra_places.clone();
    let devices = state.devices.clone();
    let current = state.model.path().to_path_buf();
    let mut children: Vec<View> = Vec::new();
    for place in places {
        let label = cx
            .tr(translation(icons::place_label(place.kind)))
            .to_string();
        children.push(side_row(
            context,
            state,
            cx,
            ids::place_id(&place),
            icons::place_mark(place.kind),
            label,
            current == place.path,
            place.path.as_path(),
        ));
    }
    for place in extra_places {
        children.push(side_row(
            context,
            state,
            cx,
            ids::extra_place_id(&place),
            icons::file_mark(FileKind::Folder),
            place.label.clone(),
            current == place.path,
            place.path.as_path(),
        ));
    }
    if !devices.is_empty() {
        children.push(side_header(cx, Msg::PICKER_DEVICES));
        for device in devices {
            let label = device
                .label
                .clone()
                .unwrap_or_else(|| cx.msg(Msg::PICKER_DEVICE_ROOT));
            children.push(side_row(
                context,
                state,
                cx,
                ids::device_id(&device),
                icons::device_mark(),
                label,
                current == device.path,
                device.path.as_path(),
            ));
        }
    }
    if let Some(volumes) = &state.volumes
        && let VolumesState::Ready(removable) = volumes.state()
        && !removable.is_empty()
    {
        children.push(side_header(cx, Msg::PICKER_REMOVABLE));
        for volume in removable.iter() {
            let label = volume
                .label
                .clone()
                .unwrap_or_else(|| cx.msg(Msg::PICKER_REMOVABLE_UNNAMED));
            children.push(side_row(
                context,
                state,
                cx,
                ids::mountable_id(&volume.id),
                icons::device_mark(),
                label,
                false,
                Path::new(""),
            ));
        }
    }
    let list = View::column()
        .padding(Insets::all(PADDING))
        .gap(2.0)
        .children(children);
    View::stack()
        .class(crate::style::SIDEBAR)
        .relative()
        .width(width)
        .height(height)
        .child(
            Scroll::vertical()
                .node_id(ids::sidebar_scroll_id())
                .width(width)
                .height(height)
                .child(list),
        )
        .child(Scrollbar::vertical(ids::sidebar_scroll_id()).conf(scrollbar_conf(pack)))
        .into()
}

pub(super) fn side_row(
    context: &Context,
    state: &PickerState,
    cx: &mut Cx<'_>,
    id: Id,
    mark: IconSource,
    label: String,
    selected: bool,
    folder: &Path,
) -> View {
    let _ = cx.drag_over_within(id);
    let drag_over =
        !folder.as_os_str().is_empty() && cx.drag_over() == Some(id) && state.drop_accepts(folder);
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let mut row = NavRailEntry::new(label)
        .node_id(id)
        .class(crate::style::SIDE_ROW)
        .cross_pos(0.5)
        .selected(selected)
        .on_click(move || {
            let outcome = runtime.state.borrow_mut().changed(id, Change::Activated);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
        })
        .on(EventKind::SecondaryClick, {
            let runtime = Rc::clone(&context.runtime);
            let revision = context.revision.clone();
            move |event| menu_request(&runtime, &revision, id, event)
        })
        .slot(NavRailEntry::LEADING, icon_view(mark, MARK_SIZE, None));
    if drag_over {
        row = row.class(crate::style::DROP_TARGET);
    }
    if !folder.as_os_str().is_empty() {
        row = row.accept_drop([uri_list::MIME]);
        row = drop_events(row, context, id);
    }
    row.into()
}

pub(super) fn side_header(cx: &Cx<'_>, message: Msg) -> View {
    View::row()
        .padding(Insets::new(8.0, 12.0, 8.0, 4.0))
        .cross_align(0.0)
        .cross_pos(0.5)
        .child(ui_core::text(cx.msg(message)).class(crate::style::HEADING))
        .into()
}

pub(super) fn panel(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    width: f32,
    height: f32,
) -> View {
    let panel = Id::str(PANEL);
    let destination = state.model.path().to_path_buf();
    let accepts = state.drop_accepts(&destination);
    let _ = cx.drag_over_within(panel);
    let drag_over = accepts && cx.drag_over() == Some(panel);
    let inner = (width - 2.0 * PADDING).max(0.0);
    let mut children: Vec<View> = Vec::new();
    if state.layout == Layout::Grid {
        let columns = grid_columns(inner);
        state.columns = columns;
        let cell = grid_cell_width(inner, columns);
        children.push(grid(
            context, state, cx, width, inner, height, columns, cell,
        ));
    } else {
        let content = inner.max(list_min_width());
        let list_height = (height - HEADER_HEIGHT - RULE).max(0.0);
        // The header owns the horizontal offset; the rows follow it rather than scrolling
        // themselves, so a column stays under its heading.
        let shift = cx
            .scroll_of(ids::header_scroll_id())
            .map_or(0.0, |geom| geom.offset_x);
        children.push(header(cx, width, content));
        children.push(
            View::column()
                .class(crate::style::RULE)
                .width(width - 2.0 * (PADDING + COLUMN_INSET))
                .height(RULE)
                .padding(Insets::new(
                    PADDING + COLUMN_INSET,
                    0.0,
                    PADDING + COLUMN_INSET,
                    0.0,
                ))
                .child(View::column().class(crate::style::RULE).size(SizeClass {
                    width: AxisSize::fill(0.0, 0.0),
                    height: AxisSize::fixed(RULE),
                    grow_x: Grow::No,
                    grow_y: Grow::No,
                }))
                .into(),
        );
        children.push(list(context, state, cx, width, content, list_height, shift));
    }
    let mut panel = View::column()
        .node_id(panel)
        .class(crate::style::PANEL)
        .width(width)
        .height(height)
        .children(children);
    if accepts {
        panel = panel.accept_drop([uri_list::MIME]);
    }
    if drag_over {
        panel = panel.class(crate::style::DROP_TARGET);
    }
    drop_events(panel, context, Id::str(PANEL)).into()
}

pub(super) fn grid_columns(inner: f32) -> usize {
    let pitch = GRID_CELL_WIDTH + GRID_GAP;
    (((inner + GRID_GAP) / pitch).floor() as usize).max(1)
}

pub(super) fn grid_cell_width(inner: f32, columns: usize) -> f32 {
    let gaps = GRID_GAP * (columns.saturating_sub(1)) as f32;
    ((inner - gaps) / columns as f32).max(GRID_CELL_WIDTH)
}

pub(super) fn header(cx: &mut Cx<'_>, viewport: f32, content: f32) -> View {
    let width = content + 2.0 * PADDING;
    let name_width = column_width(content, SIZE_COLUMN, MODIFIED_COLUMN);
    let row = View::row()
        .node_id(Id::str(HEADER).with("row"))
        .width(width)
        .height(HEADER_HEIGHT)
        .padding(Insets::new(
            PADDING + COLUMN_INSET,
            0.0,
            PADDING + COLUMN_INSET,
            0.0,
        ))
        .gap(GAP)
        .cross_align(0.0)
        .cross_pos(0.5)
        .child(View::column().width(MARK_SIZE).height(1.0))
        .child(cell_text(
            cx.msg(Msg::PICKER_NAME),
            name_width,
            TextAlign::Start,
        ))
        .child(cell_text(
            cx.msg(Msg::PICKER_SIZE),
            SIZE_COLUMN,
            TextAlign::End,
        ))
        .child(cell_text(
            cx.msg(Msg::PICKER_MODIFIED),
            MODIFIED_COLUMN,
            TextAlign::End,
        ));
    // The column rules are shorter than the header and do not meet its edges, so the
    // header reads as one strip rather than as three boxes.
    let rule_height = 14.0;
    let left = PADDING + COLUMN_INSET;
    let first = left + MARK_SIZE + GAP + name_width + GAP * 0.5;
    let second = first + GAP * 0.5 + SIZE_COLUMN + GAP * 0.5;
    let mut strip = View::stack()
        .node_id(Id::str(HEADER))
        .width(width)
        .height(HEADER_HEIGHT)
        .child(row);
    for (index, x) in [first, second].into_iter().enumerate() {
        strip = strip.child(
            View::column()
                .node_id(Id::str(HEADER).with("rule").with(index))
                .class(crate::style::RULE)
                .width(RULE)
                .height(rule_height)
                .offset(x - RULE * 0.5, (HEADER_HEIGHT - rule_height) * 0.5),
        );
    }
    // The header is its own horizontal scroller: its labels stay over their columns, and
    // the list below follows the same offset rather than squeezing the columns out.
    Scroll::horizontal()
        .node_id(ids::header_scroll_id())
        .width(viewport)
        .height(HEADER_HEIGHT)
        .child(strip)
        .into()
}

pub(super) fn cell_text(label: String, width: f32, align: TextAlign) -> View {
    ui_core::text(label)
        .class(crate::style::HEADING)
        .text_align(align)
        .width(width)
        .into()
}

pub(super) fn list(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    viewport: f32,
    content: f32,
    height: f32,
    shift: f32,
) -> View {
    let pack = state.pack;
    let scroller = ids::list_id(state.model.path());
    if state.model.rows().is_empty() {
        return empty_message(context, state, cx);
    }
    let count = state.model.rows().len();
    let axis = match ui_core::layout::virtual_axis::FixedAxis::new(count, ROW_HEIGHT, 0.0, 0.0, 0.0)
    {
        Ok(axis) => axis,
        Err(error) => {
            log::error!("Picker list geometry rejected: {error}");
            return View::empty();
        }
    };
    let geometry = cx.scroll_of(scroller);
    let viewport_height = geometry.map_or(height, |geometry| geometry.viewport_h);
    let offset = geometry
        .map_or(0.0, |geometry| geometry.offset_y)
        .clamp(0.0, (axis.extent() - viewport_height).max(0.0));
    let window = match axis.window(offset, viewport_height, ROW_HEIGHT * 3.0) {
        Ok(window) => window,
        Err(error) => {
            log::error!("Picker list window rejected: {error}");
            return View::empty();
        }
    };
    let mut rows: Vec<View> = Vec::new();
    if window.before > 0.0 {
        rows.push(spacer(scroller.with("above"), content, window.before));
    }
    for index in window.realized {
        let entry = state.model.rows()[index].clone();
        rows.push(row(context, state, cx, &entry, index, content, shift));
    }
    if window.after > 0.0 {
        rows.push(spacer(scroller.with("below"), content, window.after));
    }
    let contents = View::column()
        .width(content)
        .padding(Insets::new(PADDING, 0.0, PADDING, 0.0))
        .children(rows);
    View::stack()
        .relative()
        .width(viewport)
        .height(height)
        .child(
            Scroll::vertical()
                .node_id(scroller)
                .width(viewport)
                .height(height)
                .child(contents),
        )
        .child(Scrollbar::vertical(scroller).conf(scrollbar_conf(pack)))
        .on(EventKind::SecondaryClick, {
            let runtime = Rc::clone(&context.runtime);
            let revision = context.revision.clone();
            move |event| menu_request(&runtime, &revision, scroller, event)
        })
        .into()
}

pub(super) fn spacer(id: Id, width: f32, height: f32) -> View {
    View::column()
        .key(id)
        .node_id(id)
        .width(width)
        .height(height)
        .into()
}

pub(super) fn grid(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    viewport: f32,
    content: f32,
    height: f32,
    columns: usize,
    cell_width: f32,
) -> View {
    let pack = state.pack;
    let scroller = ids::grid_id(state.model.path());
    if state.model.rows().is_empty() {
        return empty_message(context, state, cx);
    }
    let count = state.model.rows().len();
    let rows = count.div_ceil(columns);
    let axis =
        match ui_core::layout::virtual_axis::FixedAxis::new(rows, GRID_ROW_PITCH, 0.0, 0.0, 0.0) {
            Ok(axis) => axis,
            Err(error) => {
                log::error!("Picker grid geometry rejected: {error}");
                return View::empty();
            }
        };
    let geometry = cx.scroll_of(scroller);
    let viewport_height = geometry.map_or(height, |geometry| geometry.viewport_h);
    let offset = geometry
        .map_or(0.0, |geometry| geometry.offset_y)
        .clamp(0.0, (axis.extent() - viewport_height).max(0.0));
    let window = match axis.window(offset, viewport_height, GRID_ROW_PITCH * 2.0) {
        Ok(window) => window,
        Err(error) => {
            log::error!("Picker grid window rejected: {error}");
            return View::empty();
        }
    };
    let mut children: Vec<View> = Vec::new();
    if window.before > 0.0 {
        children.push(spacer(scroller.with("above"), content, window.before));
    }
    for row in window.realized {
        children.push(grid_row(
            context, state, cx, row, columns, cell_width, content,
        ));
    }
    if window.after > 0.0 {
        children.push(spacer(scroller.with("below"), content, window.after));
    }
    let contents = View::column().class(crate::style::GRID).children(children);
    View::stack()
        .relative()
        .width(viewport)
        .height(height)
        .child(
            Scroll::vertical()
                .node_id(scroller)
                .width(viewport)
                .height(height)
                .child(contents),
        )
        .child(Scrollbar::vertical(scroller).conf(scrollbar_conf(pack)))
        .on(EventKind::SecondaryClick, {
            let runtime = Rc::clone(&context.runtime);
            let revision = context.revision.clone();
            move |event| menu_request(&runtime, &revision, scroller, event)
        })
        .into()
}

pub(super) fn grid_row(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    row: usize,
    columns: usize,
    cell_width: f32,
    width: f32,
) -> View {
    let first = row * columns;
    let last = (first + columns).min(state.model.rows().len());
    let mut cells = Vec::new();
    for index in first..last {
        let entry = state.model.rows()[index].clone();
        cells.push(grid_cell(
            context, state, cx, &entry, index, columns, cell_width,
        ));
    }
    View::row()
        .key(ids::grid_row_id(row))
        .node_id(ids::grid_row_id(row))
        .width(width)
        .height(GRID_ROW_PITCH)
        .padding(Insets::new(0.0, 0.0, 0.0, GRID_GAP))
        .gap(GRID_GAP)
        .cross_align(0.0)
        .children(cells)
        .into()
}

pub(super) fn grid_cell(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    entry: &Entry,
    index: usize,
    columns: usize,
    width: f32,
) -> View {
    let id = ids::grid_cell_id(entry);
    let is_selected = state.model.is_selected(index);
    let focused = state.model.is_cursor(index);
    let _ = cx.drag_over_within(id);
    let drag_over = cx.drag_over() == Some(id) && state.drop_accepts(&entry.path);
    let hidden = entry.hidden;
    let cut = state.is_cut(&entry.path);
    let renaming = state
        .rename
        .as_ref()
        .is_some_and(|field| field.path == entry.path);
    let payload = drag_payload(state, index);
    let modifiers = context.modifiers;
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let mut cell = Pressable::new()
        .key(id)
        .column()
        .node_id(id)
        .class(crate::style::CELL)
        .role(Role::LIST_ITEM)
        .focusability(Focusability::None)
        .width(width)
        .cross_pos(0.5)
        .checked(is_selected)
        .on(EventKind::Click, move |event| {
            if renaming {
                return;
            }
            let gesture = RowGesture {
                index,
                drag_row: None,
                modifiers,
                trigger: Some(RowTrigger::Click {
                    clicks: event.clicks,
                }),
            };
            let outcome = runtime.state.borrow_mut().row_gesture(gesture);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
        })
        .on(EventKind::SecondaryClick, {
            let runtime = Rc::clone(&context.runtime);
            let revision = context.revision.clone();
            move |event| menu_request(&runtime, &revision, id, event)
        })
        .on(
            EventKind::DragStarted
                | EventKind::DragMoved
                | EventKind::DragDropped
                | EventKind::DragCancelled,
            {
                let runtime = Rc::clone(&context.runtime);
                let revision = context.revision.clone();
                move |event| {
                    drag_event(
                        &runtime,
                        &revision,
                        id,
                        index,
                        Some((columns, width + GRID_GAP, GRID_ROW_PITCH)),
                        modifiers,
                        event,
                    );
                }
            },
        );
    if !renaming {
        cell = cell.drag_data(payload).drag_out();
    } else {
        cell = cell.class(crate::style::RENAMING);
    }
    if hidden {
        cell = cell.class(crate::style::HIDDEN);
    }
    if cut {
        cell = cell.class(crate::style::CUT);
    }
    cell = cell.child(mark(state, cx, entry, id.with("mark"), GRID_IMAGE));
    if renaming {
        cell = cell.child(rename_field(context, state, cx, width - 12.0));
    } else {
        let (anchor, descriptions) = name_tooltip(
            state,
            cx,
            id.with("name"),
            id,
            &entry.name,
            crate::style::CAPTION_SIZE,
            width - 2.0 * GRID_PADDING,
        );
        cell = cell.described_by(descriptions);
        cell = cell.child(
            ui_core::text(shown_name(state, entry))
                .node_id(id.with("name"))
                .bind(&anchor)
                .class(crate::style::NAME)
                .text_align(TextAlign::Center),
        );
    }
    if entry.directory {
        cell = cell.accept_drop([uri_list::MIME]);
        cell = drop_events(cell, context, id);
    }
    if focused {
        cell = cell.class(crate::style::CURSOR);
    }
    if drag_over {
        cell = cell.class(crate::style::DROP_TARGET);
    }
    cell.into()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use ui_platform::listing::{ListingRequest, ListingState};

    use super::*;
    use crate::PickerOptions;
    use ui_core::{NodeId, Reconciler};

    struct Answers(RefCell<HashMap<ListingRequest, ListingState>>);

    impl crate::ListingSource for Answers {
        fn read_untracked(&self, request: &ListingRequest) -> ListingState {
            self.0
                .borrow()
                .get(request)
                .cloned()
                .unwrap_or(ListingState::Loading)
        }

        fn invalidate(&self, _path: &Path) {}
    }

    fn entry(path: &str) -> Entry {
        Entry {
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            path: PathBuf::from(path),
            kind: FileKind::Generic,
            directory: false,
            link: false,
            len: 1,
            modified: None,
            hidden: false,
        }
    }

    fn state() -> PickerState {
        let entries = ["a", "b", "c", "d"]
            .into_iter()
            .map(|name| entry(&format!("/root/{name}")))
            .collect();
        let answers = Answers(RefCell::new(HashMap::from([(
            ListingRequest::new("/root"),
            ListingState::Ready(Arc::new(entries)),
        )])));
        let mut state = PickerState::new(PickerOptions::new(
            answers,
            "/root",
            crate::tests::pack_of,
            ui_core::Env::root(),
        ));
        state.model.poll();
        state
    }

    fn node_with_id(reconciler: &Reconciler, id: Id) -> Option<NodeId> {
        let mut pending = vec![reconciler.root()?];
        while let Some(candidate) = pending.pop() {
            let node = reconciler.node(candidate)?;
            if node.style.as_ref().and_then(|facts| facts.node_id) == Some(id) {
                return Some(candidate);
            }
            pending.extend(node.children.iter().copied());
        }
        None
    }

    #[test]
    fn a_shifted_grid_window_mounts_new_cells_instead_of_reusing_checked_ones() {
        let signals = ui_core::SignalStore::shared();
        let mut store = ui_core::AnimStore::new();
        let mut cx = Cx::new(&mut store, 0, 900, 600, 10.0, 1.0 / 60.0, 1.0, None);
        cx.attach_signals(signals.clone());
        let revision = Signal::new(&signals, Id::str("picker/test/revision"), || 0u64);

        let state = state();
        let entries: Vec<Entry> = state.model.rows().to_vec();
        let runtime = Runtime::new(state, Box::new(|_: PickerOutcome| {}));
        let context = Context {
            runtime: Rc::clone(&runtime),
            revision,
            modifiers: Modifiers::NONE,
            width: 900.0,
            height: 600.0,
        };
        let mut state = runtime.state.borrow_mut();
        state.model.select_first();

        let mut reconciler = Reconciler::new();
        reconciler.render(
            grid_row(&context, &mut state, &mut cx, 0, 2, 116.0, 248.0),
            &mut cx,
        );
        let old_a = node_with_id(&reconciler, ids::grid_cell_id(&entries[0]))
            .expect("the selected first-row cell");
        let old_b = node_with_id(&reconciler, ids::grid_cell_id(&entries[1]))
            .expect("the second first-row cell");

        reconciler.render(
            grid_row(&context, &mut state, &mut cx, 1, 2, 116.0, 248.0),
            &mut cx,
        );
        let new_c = node_with_id(&reconciler, ids::grid_cell_id(&entries[2]))
            .expect("the first cell in the next row");
        let new_d = node_with_id(&reconciler, ids::grid_cell_id(&entries[3]))
            .expect("the second cell in the next row");

        assert_ne!(
            old_a, new_c,
            "the selected cell's retained node must not become the unselected cell below it"
        );
        assert_ne!(
            old_b, new_d,
            "a shifted grid row must not inherit any cell node by position"
        );
    }

    #[test]
    fn a_shifted_list_window_mounts_a_new_row_instead_of_reusing_the_checked_one() {
        let signals = ui_core::SignalStore::shared();
        let mut store = ui_core::AnimStore::new();
        let mut cx = Cx::new(&mut store, 0, 900, 600, 10.0, 1.0 / 60.0, 1.0, None);
        cx.attach_signals(signals.clone());
        let revision = Signal::new(&signals, Id::str("picker/test/list/revision"), || 0u64);

        let state = state();
        let entries: Vec<Entry> = state.model.rows().to_vec();
        let runtime = Runtime::new(state, Box::new(|_: PickerOutcome| {}));
        let context = Context {
            runtime: Rc::clone(&runtime),
            revision,
            modifiers: Modifiers::NONE,
            width: 900.0,
            height: 600.0,
        };
        let mut state = runtime.state.borrow_mut();
        state.model.select_first();

        let mut reconciler = Reconciler::new();
        reconciler.render(
            row(&context, &mut state, &mut cx, &entries[0], 0, 480.0, 0.0),
            &mut cx,
        );
        let old =
            node_with_id(&reconciler, ids::row_id(&entries[0])).expect("the selected first row");

        reconciler.render(
            row(&context, &mut state, &mut cx, &entries[1], 1, 480.0, 0.0),
            &mut cx,
        );
        let new = node_with_id(&reconciler, ids::row_id(&entries[1])).expect("the next row");

        assert_ne!(
            old, new,
            "a shifted list window must not transfer the selected row node to the next entry"
        );
    }
}

pub(super) fn row(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    entry: &Entry,
    index: usize,
    width: f32,
    shift: f32,
) -> View {
    let id = ids::row_id(entry);
    let is_selected = state.model.is_selected(index);
    let focused = state.model.is_cursor(index);
    let _ = cx.drag_over_within(id);
    let drag_over = cx.drag_over() == Some(id) && state.drop_accepts(&entry.path);
    let name_width = column_width(width, SIZE_COLUMN, MODIFIED_COLUMN);
    let hidden = entry.hidden;
    let cut = state.is_cut(&entry.path);
    let renaming = state
        .rename
        .as_ref()
        .is_some_and(|field| field.path == entry.path);
    let size_text = if entry.directory {
        String::new()
    } else {
        format_size(entry.len)
    };
    let modified_text = modified_label(entry.modified);
    let payload = drag_payload(state, index);
    let modifiers = context.modifiers;
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let mut row = Pressable::new()
        .key(id)
        .node_id(id)
        .class(crate::style::ROW)
        .role(Role::LIST_ITEM)
        .focusability(Focusability::None)
        .cross_pos(0.5)
        .checked(is_selected)
        .on(EventKind::Click, move |event| {
            if renaming {
                return;
            }
            let gesture = RowGesture {
                index,
                drag_row: None,
                modifiers,
                trigger: Some(RowTrigger::Click {
                    clicks: event.clicks,
                }),
            };
            let outcome = runtime.state.borrow_mut().row_gesture(gesture);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
        })
        .on(EventKind::SecondaryClick, {
            let runtime = Rc::clone(&context.runtime);
            let revision = context.revision.clone();
            move |event| menu_request(&runtime, &revision, id, event)
        })
        .on(
            EventKind::DragStarted
                | EventKind::DragMoved
                | EventKind::DragDropped
                | EventKind::DragCancelled,
            {
                let runtime = Rc::clone(&context.runtime);
                let revision = context.revision.clone();
                move |event| {
                    drag_event(&runtime, &revision, id, index, None, modifiers, event);
                }
            },
        );
    if !renaming {
        row = row.drag_data(payload).drag_out();
    } else {
        row = row.class(crate::style::RENAMING);
    }
    if hidden {
        row = row.class(crate::style::HIDDEN);
    }
    if cut {
        row = row.class(crate::style::CUT);
    }
    row = row.child(mark(state, cx, entry, id.with("mark"), MARK_SIZE));
    if renaming {
        row = row.child(rename_field(context, state, cx, name_width.max(80.0)));
    } else {
        let (anchor, descriptions) = name_tooltip(
            state,
            cx,
            id.with("name"),
            id,
            &entry.name,
            crate::style::BODY_SIZE,
            name_width,
        );
        row = row.described_by(descriptions);
        row = row.child(
            ui_core::text(shown_name(state, entry))
                .node_id(id.with("name"))
                .bind(&anchor)
                .class(crate::style::NAME)
                .width(name_width),
        );
    }
    row = row
        .child(
            ui_core::text(size_text)
                .class(crate::style::META)
                .text_align(TextAlign::End)
                .width(SIZE_COLUMN),
        )
        .child(
            ui_core::text(modified_text)
                .class(crate::style::META)
                .text_align(TextAlign::End)
                .width(MODIFIED_COLUMN),
        );
    if entry.directory {
        row = row.accept_drop([uri_list::MIME]);
        row = drop_events(row, context, id);
    }
    if focused {
        row = row.class(crate::style::CURSOR);
    }
    if drag_over {
        row = row.class(crate::style::DROP_TARGET);
    }
    row.offset(-shift, 0.0).into()
}

pub(super) fn empty_message(context: &Context, state: &PickerState, cx: &mut Cx<'_>) -> View {
    let (message, reason) = match &state.model.load {
        Load::Loading if state.model.searching() => (Msg::PICKER_SEARCHING, None),
        Load::Failed(reason) => (Msg::PICKER_FAILED, Some(reason.to_string())),
        Load::Ready if state.model.searching() => (Msg::PICKER_NO_MATCHES, None),
        Load::Loading => (Msg::PICKER_LOADING, None),
        Load::Ready => (Msg::PICKER_EMPTY, None),
    };
    state_message(context, state, cx, message, reason)
}

pub(super) fn state_message(
    context: &Context,
    state: &PickerState,
    cx: &mut Cx<'_>,
    message: Msg,
    reason: Option<String>,
) -> View {
    let mut panel = EmptyState::new(cx.msg(message))
        .node_id(Id::str(STATE))
        .class(crate::style::STATE_MESSAGE);
    if let Some(reason) = reason {
        panel = panel.description(reason);
    }
    if matches!(state.model.load, Load::Failed(_)) {
        panel = panel.slot(
            EmptyState::ACTIONS,
            pack_button(
                context,
                cx,
                ids::retry_id(),
                cx.msg(Msg::PICKER_RETRY),
                false,
                false,
            ),
        );
    }
    let list = ids::list_id(state.model.path());
    panel
        .on(EventKind::SecondaryClick, {
            let runtime = Rc::clone(&context.runtime);
            let revision = context.revision.clone();
            move |event| menu_request(&runtime, &revision, list, event)
        })
        .into()
}
