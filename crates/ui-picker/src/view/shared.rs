use super::prelude::*;
use super::*;

pub(super) fn drop_events<T>(control: T, context: &Context, id: Id) -> T
where
    T: Interactive,
{
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let control = control.on(EventKind::DropEntered, move |event| {
        let Some(DropPhase::Entered { types, .. }) = event.drop.clone() else {
            return;
        };
        event.stop();
        let _ = runtime
            .state
            .borrow_mut()
            .changed(id, Change::DragEntered { types });
        revision.update(|value| *value = value.wrapping_add(1));
    });
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let control = control.on(EventKind::DropLeft, move |event| {
        event.stop();
        let _ = runtime.state.borrow_mut().changed(id, Change::DragExited);
        revision.update(|value| *value = value.wrapping_add(1));
    });
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    control.on(EventKind::Drop, move |event| {
        let Some(DropPhase::Dropped(report)) = event.drop.clone() else {
            return;
        };
        event.stop();
        runtime.note_drop(report.effect, report.performer);
        runtime.state.borrow_mut().drop_received(id, report);
        revision.update(|value| *value = value.wrapping_add(1));
    })
}

pub(super) fn menu_request(
    runtime: &Rc<Runtime>,
    revision: &Signal<u64>,
    id: Id,
    event: &mut EventCtx<'_>,
) {
    event.stop();
    let at = event.pointer.unwrap_or(Point::ZERO);
    let outcome = runtime
        .state
        .borrow_mut()
        .changed(id, Change::MenuRequested(at));
    revision.update(|value| *value = value.wrapping_add(1));
    if let Some(outcome) = outcome {
        runtime.finish(outcome);
    }
}

pub(super) fn drag_event(
    runtime: &Rc<Runtime>,
    revision: &Signal<u64>,
    id: Id,
    index: usize,
    grid: Option<(usize, f32, f32)>,
    modifiers: Modifiers,
    event: &mut EventCtx<'_>,
) {
    let mut state = runtime.state.borrow_mut();
    match event.drag {
        Some(ui_core::input::handlers::DragPhase::Started { .. }) => {
            let _ = state.changed(id, Change::DragStarted);
        }
        Some(ui_core::input::handlers::DragPhase::Moved { .. }) => {
            let local = event.local.unwrap_or(Point::ZERO);
            let drag_row = match grid {
                None => {
                    let row = (index as f32 + (local.y / ROW_HEIGHT).floor()).max(0.0) as usize;
                    Some(row)
                }
                Some((columns, cell_pitch, row_pitch)) => {
                    let column = (local.x / cell_pitch)
                        .floor()
                        .clamp(0.0, (columns - 1) as f32) as usize;
                    let row = (index / columns) as f32 + (local.y / row_pitch).floor();
                    let row = row.max(0.0) as usize;
                    Some((row * columns + column).min(state.model.rows().len().saturating_sub(1)))
                }
            };
            let gesture = RowGesture {
                index,
                drag_row,
                modifiers,
                trigger: None,
            };
            let outcome = state.row_gesture(gesture);
            drop(state);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
            return;
        }
        Some(ui_core::input::handlers::DragPhase::Dropped { target, .. }) => {
            let open_question = state.drop_menu.is_some();
            let moved = runtime.take_drop().is_some_and(|(effect, performer)| {
                effect == DropEffect::Move && performer == ui_core::Performer::Source
            });
            if !open_question && moved {
                state.finish_outgoing_move();
            }
            if state.row_index(id).is_some() {
                state.model.end_drag();
                state.drag_paths.clear();
            }
            let _ = target;
        }
        Some(ui_core::input::handlers::DragPhase::Cancelled) | None => {
            state.drag_paths.clear();
            if state.row_index(id).is_some() {
                state.model.end_drag();
            }
        }
    }
    drop(state);
    revision.update(|value| *value = value.wrapping_add(1));
}

pub(super) fn mark(state: &mut PickerState, cx: &Cx<'_>, entry: &Entry, id: Id, size: f32) -> View {
    let pixels = (size * cx.scale()).round().max(1.0) as u32;
    let thumbnail = state.thumbnails.as_ref().and_then(|thumbnails| {
        let request = state.model.thumbnail_request(entry, state.policy, pixels)?;
        match thumbnails.read(cx, &request) {
            ThumbnailState::Ready(image) => Some(image),
            ThumbnailState::Loading | ThumbnailState::Unavailable => None,
        }
    });
    if let Some(image) = thumbnail {
        return image_mark(cx, image, id, size);
    }
    let request = FileIconRequest::new(entry.path.as_path(), entry.kind, entry.link, pixels);
    let icon = state
        .file_icons
        .as_ref()
        .map(|icons| icons.read(cx, &request));
    if let Some(FileIconState::Ready(image)) = icon {
        return image_mark(cx, image, id, size);
    }
    icon_view(icons::file_mark(entry.kind), size, None)
}

pub(super) fn image_mark(cx: &Cx<'_>, image: ImageEntry, id: Id, size: f32) -> View {
    cx.register_image(image.clone());
    View::column()
        .node_id(id)
        .width(size)
        .height(size)
        .background_image(image.id, ImageFit::Contain)
        .sense(Sense::PASS_THROUGH)
        .into()
}

pub(super) fn icon_view(source: IconSource, size: f32, ink: Option<Color>) -> View {
    match source {
        IconSource::Glyph {
            family,
            glyph,
            fill,
            weight,
            grade,
        } => {
            let mut icon = Icon::from_parts(family, glyph)
                .size(size)
                .fill(fill)
                .weight(weight)
                .grade(grade);
            if let Some(ink) = ink {
                icon = icon.ink(ink);
            }
            icon.view().into()
        }
        IconSource::Custom(_) => View::column().width(size).height(size).into(),
    }
}

pub(super) fn drag_payload(state: &PickerState, index: usize) -> Rc<DragData> {
    state.row_drag_payload(index)
}

pub(super) fn shown_name(state: &PickerState, entry: &Entry) -> String {
    if state.model.searching()
        && let Ok(relative) = entry.path.strip_prefix(state.model.path())
    {
        let shown = relative.to_string_lossy();
        if !shown.is_empty() {
            return shown.into_owned();
        }
    }
    entry.name.clone()
}

pub(super) fn column_width(width: f32, size: f32, modified: f32) -> f32 {
    (width - 2.0 * COLUMN_INSET - MARK_SIZE - 3.0 * GAP - size - modified).max(NAME_MIN_COLUMN)
}

pub(super) fn list_min_width() -> f32 {
    2.0 * COLUMN_INSET + MARK_SIZE + 3.0 * GAP + NAME_MIN_COLUMN + SIZE_COLUMN + MODIFIED_COLUMN
}

pub(super) fn format_size(len: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if len < 1024 {
        return format!("{len} B");
    }
    let mut value = len as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub(super) fn modified_label(modified: Option<std::time::Duration>) -> String {
    let Some(modified) = modified else {
        return String::new();
    };
    let days = (modified.as_secs() / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

pub(super) fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month as u8, day as u8)
}

pub(super) fn translation(message: Msg) -> &'static str {
    message.spec().id
}

pub(super) fn progress_percent(running: &crate::Running) -> u32 {
    let (done, total) = progress_counts(running);
    if total == 0 {
        return 0;
    }
    ((u128::from(done.min(total)) * 100) / u128::from(total)) as u32
}

pub(super) fn progress_fraction(running: &crate::Running) -> Option<f64> {
    let (done, total) = progress_counts(running);
    (total > 0).then(|| done.min(total) as f64 / total as f64)
}

fn progress_counts(running: &crate::Running) -> (u64, u64) {
    if running.bytes_total > 0 {
        (running.bytes_done, running.bytes_total)
    } else {
        (running.done, running.total)
    }
}

/// A path on one card line.
///
/// One too wide for the card loses its middle: the name at the end identifies the item and
/// the deepest folders are how a reader recognises it, so neither end is the one to cut.
/// With no measurer the painter's own end ellipsis is what stands.
pub(super) fn path_line(path: &Path, cx: &Cx<'_>, max_width: f32) -> String {
    let full = path.display().to_string();
    let width_of = |body: &str| {
        let block = TextBlock::plain(body.to_string(), TextStyle::new(crate::style::CAPTION_SIZE));
        cx.text_size(&block, f32::INFINITY).map(|size| size.w)
    };
    let Some(width) = width_of(&full) else {
        return full;
    };
    if width <= max_width {
        return full;
    }
    let chars: Vec<char> = full.chars().collect();
    let mut tail = 0usize;
    let mut low = 0usize;
    let mut high = chars.len();
    while low < high {
        let mid = (low + high).div_ceil(2);
        let candidate = ellipsized(&chars[chars.len() - mid..]);
        match width_of(&candidate) {
            Some(width) if width <= max_width => {
                low = mid;
                tail = mid;
            }
            _ => high = mid - 1,
        }
    }
    if tail == 0 {
        return full;
    }
    // The tail starts at a separator where one follows, so the ellipsis replaces whole
    // folders instead of the front of a name; cutting only shortens what fits.
    let start = chars.len() - tail;
    let cut = (start..chars.len())
        .find(|&index| is_separator(chars[index]))
        .unwrap_or(start);
    ellipsized(&chars[cut..])
}

pub(super) fn ellipsized(tail: &[char]) -> String {
    std::iter::once('…').chain(tail.iter().copied()).collect()
}

pub(super) fn is_separator(glyph: char) -> bool {
    glyph == '\\' || glyph == '/'
}

/// Show the full name of the row the pointer rests on, when its label is cut.
///
/// The delay is application state, not an engine fact: the row's own age counts while the
/// pointer rests on a cut name, and leaving forgets it, so a second visit waits again.
pub(super) fn name_tooltip(
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    name_id: Id,
    row: Id,
    name: &str,
    size: f32,
    width: f32,
) -> (ElementRef, Vec<ElementRef>) {
    let age_id = row.with("tooltip-age");
    let anchor = cx
        .use_signal(name_id.with("tooltip-anchor"), ElementRef::new)
        .get();
    let description = cx
        .use_signal(row.with("tooltip-description"), ElementRef::new)
        .get();
    let hovered = cx.hovered_within(row);
    if overlays_cover(state) || !hovered {
        cx.forget_age(age_id);
        return (anchor, Vec::new());
    }
    if !text_width_px(name, cx, size).is_some_and(|measured| measured > width) {
        cx.forget_age(age_id);
        return (anchor, Vec::new());
    }
    state.name_tooltip_candidate = Some(anchor.clone());
    if state.name_tooltip_dismissed.as_ref() == Some(&anchor) {
        return (anchor, Vec::new());
    }
    if cx.age(age_id) >= NAME_TOOLTIP_DELAY {
        state.name_tooltip = Some((anchor.clone(), name.to_string(), description.clone()));
        return (anchor, vec![description]);
    }
    (anchor, Vec::new())
}

pub(super) fn text_width_px(text: &str, cx: &Cx<'_>, size: f32) -> Option<f32> {
    let block = TextBlock::plain(text.to_string(), TextStyle::new(size));
    cx.text_size(&block, f32::INFINITY).map(|size| size.w)
}

/// Whether something of the dialog's own stands over the list, where a tooltip would talk
/// about a row the user cannot see.
pub(super) fn overlays_cover(state: &PickerState) -> bool {
    state.menu_open.is_some()
        || state.drop_menu.is_some()
        || state.filter_menu
        || state.choice_menu.is_some()
        || state.crumb_menu.is_some()
        || state.conflict.is_some()
        || state.delete_ask.is_some()
        || state.undo_ask.is_some()
        || state.overwrite_confirm.is_some()
        || state.transfer.is_some()
        || state.rename.is_some()
        || state.failures.is_some()
        || state.properties.is_some()
}

/// The full name of a row whose column cut it: a small panel above the label.
///
/// The passive popup keeps input on the trigger and owns Escape dismissal.
pub(super) fn name_tooltip_panel(
    context: &Context,
    anchor: ElementRef,
    name: String,
    description: ElementRef,
) -> View {
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let dismissed_anchor = anchor.clone();
    Tooltip::new(&anchor)
        .node_id(Id::str("picker/name-tooltip"))
        .class(crate::style::TOOLTIP)
        .bind(&description)
        .gap(NAME_TOOLTIP_GAP)
        .on_close(move |_| {
            let mut state = runtime.state.borrow_mut();
            if state
                .name_tooltip
                .as_ref()
                .is_some_and(|(anchor, _, _)| anchor == &dismissed_anchor)
            {
                state.name_tooltip = None;
                state.name_tooltip_dismissed = Some(dismissed_anchor.clone());
                state.dirty = true;
                drop(state);
                revision.update(|value| *value = value.wrapping_add(1));
            }
        })
        .child(ui_core::text(name).max_width(NAME_TOOLTIP_WIDTH))
        .into()
}
