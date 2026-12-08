use super::prelude::*;
use super::*;

/// The scrollbar ink a legacy pack resolves for the picker.
///
/// The generic control layer does not accept a pack. This helper belongs to the
/// picker's migration-era style read and disappears with `Style`.
pub(super) fn scrollbar_conf(pack: &ui_style::Style) -> ScrollbarConf {
    ScrollbarConf {
        thumb: Color {
            a: 0.4,
            ..pack.colour_or(ui_design::CommonColor::OnSurface, Color::WHITE)
        },
        ..ScrollbarConf::default()
    }
}

pub(super) fn icon_button(
    context: &Context,
    id: Id,
    glyph: &str,
    name: String,
    expanded: Option<bool>,
    controls: Option<&ElementRef>,
) -> View {
    let action = context.clone_handle();
    let mut button = IconButton::new(name)
        .node_id(id)
        .class(crate::style::ICON_BUTTON)
        .on_click(move || action.activate(id))
        .icon(Icon::glyph(glyph, IconSet::Outlined).size(20.0).view());
    if let Some(expanded) = expanded {
        button = button.expanded(expanded);
        if expanded {
            button = button.class(crate::style::ACTIVE);
        }
    }
    if let Some(controls) = controls {
        button = button.controls(controls);
    }
    button.into()
}

pub(super) fn text_field(
    context: &Context,
    cx: &mut Cx<'_>,
    id: Id,
    value: &str,
    width: f32,
    name: &str,
    placeholder: &str,
) -> TextField {
    let runtime = Rc::clone(&context.runtime);
    let input = {
        let runtime = Rc::clone(&runtime);
        let revision = context.revision.clone();
        TextField::new(field_editor(cx, id, value))
            .node_id(id)
            .accessible_name(name)
            .on(EventKind::Click, |event| event.stop())
            .placeholder(placeholder.to_string())
            .class(crate::style::FIELD)
            .width(width)
            .height(CRUMB_HEIGHT + 2.0 * CRUMB_INSET)
            .on_input(move |text| {
                let _ = runtime.state.borrow_mut().changed(id, Change::Text(text));
                revision.update(|value| *value = value.wrapping_add(1));
            })
    };
    let input = {
        let runtime = Rc::clone(&runtime);
        let revision = context.revision.clone();
        input
            .shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), crate::OPEN)
            .shortcut(KeyChord::new(Key::Escape, Modifiers::NONE), crate::CANCEL)
            .on(EventKind::Shortcut, move |event| {
                let Some(shortcut) = event.shortcut else {
                    return;
                };
                event.stop();
                let outcome = runtime.state.borrow_mut().field_command(id, shortcut);
                revision.update(|value| *value = value.wrapping_add(1));
                if let Some(outcome) = outcome {
                    runtime.finish(outcome);
                }
            })
    };
    if id == ids::search_id() {
        let reference = cx
            .use_signal(Id::str("picker/search-region"), ElementRef::new)
            .get();
        input.bind(&reference)
    } else {
        input
    }
}

pub(super) fn field_error_reference(cx: &mut Cx<'_>, id: Id) -> ElementRef {
    cx.use_signal(id.with("error-description"), ElementRef::new)
        .get()
}

pub(super) fn field_editor(
    cx: &mut Cx<'_>,
    id: Id,
    value: &str,
) -> Signal<ui_core::input::edit::TextEditor> {
    let editor = cx.use_signal(id.with("editor"), || {
        ui_core::input::edit::TextEditor::new(value)
    });
    if editor.peek_with(|editor| editor.value().text != value) {
        editor.update(|editor| {
            editor.set_text(value);
        });
    }
    editor
}

pub(super) fn pack_button(
    context: &Context,
    _cx: &mut Cx<'_>,
    id: Id,
    label: String,
    disabled: bool,
    primary: bool,
) -> View {
    let mut button = Button::new(label)
        .node_id(id)
        .class(crate::style::BUTTON)
        .size(SizeClass {
            width: AxisSize::hug(44.0, f32::INFINITY),
            height: AxisSize::fixed(34.0),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .disabled(disabled)
        .on_click({
            let context = context.clone_handle();
            move || context.activate(id)
        });
    if primary {
        button = button.class(crate::style::PRIMARY);
    }
    button.into()
}

pub(super) fn filter_chip(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let id = ids::filter_id();
    let label = state
        .model
        .active_filter()
        .map(|filter| filter.label.clone())
        .unwrap_or_else(|| cx.msg(Msg::PICKER_FILTER_ALL_FILES));
    let anchor = cx.use_signal(filter_anchor_id(), ElementRef::new).get();
    let context = context.clone_handle();
    let chip: View = Pressable::new()
        .node_id(id)
        .class(crate::style::CHIP)
        .size(SizeClass {
            width: AxisSize::hug(62.0, f32::INFINITY),
            height: AxisSize::fixed(34.0),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .cross_pos(0.5)
        .on_click(move || context.activate(id))
        .child(ui_core::text(label).class(crate::style::LABEL))
        .child(
            Icon::glyph("expand_more", IconSet::Outlined)
                .size(ARROW_SIZE)
                .view(),
        )
        .into();
    View::row().bind(&anchor).child(chip).into()
}

/// The caller's extra controls, unfolded above the footer.
///
/// It unfolds upward from the footer rather than appearing at once: `height` is the
/// animation's value, the content keeps its full height and is aligned to the band's bottom,
/// so the band's top edge is what moves while the clip hides the part that has not arrived.
pub(super) fn choices_band(
    context: &Context,
    state: &mut PickerState,
    cx: &mut Cx<'_>,
    width: f32,
    height: f32,
) -> View {
    let mut buttons = Vec::new();
    for index in 0..state.choices.len() {
        buttons.push(choice_button(context, state, cx, index));
    }
    let controlled_region = cx
        .use_signal(Id::str("picker/options-region"), ElementRef::new)
        .get();
    let content = View::row()
        .class(crate::style::CHOICE_BAND)
        .padding(Insets::new(PADDING, 0.0, PADDING, 0.0))
        .size(SizeClass {
            width: AxisSize::hug(0.0, f32::INFINITY),
            height: AxisSize::fixed(CHOICES_HEIGHT),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .gap(GAP)
        .cross_align(0.0)
        .cross_pos(0.5)
        .children(buttons);
    View::stack()
        .node_id(Id::str("picker/choices/band"))
        .bind(&controlled_region)
        .width(width)
        .height(height)
        .clip(Clip {
            x: Overflow::Hidden,
            y: Overflow::Hidden,
        })
        .stack_align_axes(OverlayAlign::Start, OverlayAlign::End)
        .opacity((height / CHOICES_HEIGHT).clamp(0.0, 1.0))
        .child(
            View::row()
                .size(SizeClass::fixed(width, CHOICES_HEIGHT))
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Scroll::horizontal()
                        .node_id(Id::str("picker/choices"))
                        .width(width)
                        .height(CHOICES_HEIGHT)
                        .child(content),
                ),
        )
        .into()
}

pub(super) fn choice_button(
    context: &Context,
    state: &PickerState,
    cx: &mut Cx<'_>,
    index: usize,
) -> View {
    let Some(choice) = state.choices.get(index) else {
        return View::empty();
    };
    let value = state
        .choice_values
        .get(index)
        .map(String::as_str)
        .unwrap_or_default();
    let id = ids::choice_button_id(index);
    if matches!(choice.kind, ChoiceKind::Boolean) {
        let basis = choice.clone();
        let action = context.clone_handle();
        return Checkbox::controlled(
            if value == "true" {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            },
            move |request| {
                action.set_boolean_choice(index, &basis, request);
            },
        )
        .node_id(id)
        .accessible_name(choice.label.clone())
        .class(crate::style::CHOICE)
        .class(crate::style::CHECK_ROW)
        .child(ui_core::text(choice.label.clone()).class(crate::style::LABEL))
        .into();
    }
    let (label, glyph) = match &choice.kind {
        ChoiceKind::Select(options) => {
            let current = options
                .iter()
                .find(|option| option.value == value)
                .map(|option| option.label.as_str())
                .unwrap_or(value);
            (format!("{}: {current}", choice.label), "expand_more")
        }
        ChoiceKind::Boolean => (choice.label.clone(), ""),
    };
    let anchor = cx
        .use_signal(choice_anchor_id(index), ElementRef::new)
        .get();
    let context = context.clone_handle();
    let button: View = Pressable::new()
        .node_id(id)
        .class(crate::style::CHOICE)
        .size(SizeClass {
            width: AxisSize::hug(78.0, f32::INFINITY),
            height: AxisSize::fixed(32.0),
            grow_x: Grow::No,
            grow_y: Grow::No,
        })
        .cross_pos(0.5)
        .on_click(move || context.activate(id))
        .child(ui_core::text(label).class(crate::style::LABEL))
        .child(
            Icon::glyph(glyph, IconSet::Outlined)
                .size(ARROW_SIZE)
                .view(),
        )
        .into();
    View::row().bind(&anchor).child(button).into()
}

pub(super) fn answer_field(context: &Context, state: &mut PickerState, cx: &mut Cx<'_>) -> View {
    let width = (context.width * 0.4).clamp(160.0, 360.0);
    let value = state.model.answer().to_string();
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let input = TextField::new(field_editor(cx, ids::answer_id(), &value))
        .node_id(ids::answer_id())
        .accessible_name(cx.tr("picker-file-name"))
        .class(crate::style::FIELD)
        .on(EventKind::Click, |event| event.stop())
        .width(width)
        .height(34.0)
        .on_input(move |text| {
            let _ = runtime
                .state
                .borrow_mut()
                .changed(ids::answer_id(), Change::Text(text));
            revision.update(|value| *value = value.wrapping_add(1));
        });
    let id = ids::answer_id();
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    input
        .shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), crate::OPEN)
        .on(EventKind::Shortcut, move |event| {
            let Some(shortcut) = event.shortcut else {
                return;
            };
            event.stop();
            let outcome = runtime.state.borrow_mut().field_command(id, shortcut);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
        })
        .into()
}

/// The name slot of the row being renamed: an editor where the label was.
pub(super) fn rename_field(
    context: &Context,
    state: &PickerState,
    cx: &mut Cx<'_>,
    width: f32,
) -> View {
    let value = state
        .rename
        .as_ref()
        .map(|field| field.buffer.clone())
        .unwrap_or_default();
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    let invalid = state
        .rename
        .as_ref()
        .is_some_and(|field| field.error.is_some());
    let error = field_error_reference(cx, ids::rename_id());
    let input = ui_core::TextInput::new()
        .node_id(ids::rename_id())
        .accessible_name(cx.tr("picker-rename"))
        .invalid(invalid)
        .described_by(if invalid { vec![error] } else { Vec::new() })
        .class(crate::style::FIELD)
        .class(crate::style::RENAME_FIELD)
        .editor(field_editor(cx, ids::rename_id(), &value))
        .on(EventKind::Click, |event| event.stop())
        .width(width)
        .height(ROW_HEIGHT - 6.0)
        .on_input(move |text| {
            let _ = runtime
                .state
                .borrow_mut()
                .changed(ids::rename_id(), Change::Text(text));
            revision.update(|value| *value = value.wrapping_add(1));
        });
    let runtime = Rc::clone(&context.runtime);
    let revision = context.revision.clone();
    input
        .shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), crate::OPEN)
        .shortcut(KeyChord::new(Key::Escape, Modifiers::NONE), crate::CANCEL)
        .on(EventKind::Shortcut, move |event| {
            let Some(shortcut) = event.shortcut else {
                return;
            };
            event.stop();
            let outcome = runtime
                .state
                .borrow_mut()
                .field_command(ids::rename_id(), shortcut);
            revision.update(|value| *value = value.wrapping_add(1));
            if let Some(outcome) = outcome {
                runtime.finish(outcome);
            }
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_core::input::edit::TextEditor;
    use ui_core::{Event, PointerButton};
    use ui_platform::template_frame::TemplateFrame;

    #[test]
    fn picker_fields_follow_model_changes_and_keep_pointer_selection_inside_the_field() {
        let state = crate::tests::state_with("/root", &["alpha.txt"]);
        let runtime = Runtime::new(state, Box::new(|_| {}));
        runtime.state.borrow_mut().model.poll();
        runtime
            .state
            .borrow_mut()
            .open_rename(PathBuf::from("/root/alpha.txt"), "alpha.txt".to_string());
        let mut frame = TemplateFrame::new(
            ui_platform::surface::SurfaceHost::new(),
            ui_core::SignalStore::shared(),
        );
        frame.set_style_pass(
            Some(Rc::new(ui_platform::style_pass::CssStyleResolver::new())),
            None,
        );
        let editor_slot = Rc::new(RefCell::new(None::<Signal<TextEditor>>));
        let row_clicks = Rc::new(Cell::new(0));
        let revision = Signal::new(frame.signals(), Id::str("revision"), || 0u64);
        let build = |cx: &mut Cx<'_>| {
            let _ = revision.get();
            let context = Context {
                runtime: Rc::clone(&runtime),
                revision: revision.clone(),
                modifiers: Modifiers::NONE,
                width: 240.0,
                height: 60.0,
            };
            let mut state = runtime.state.borrow_mut();
            state.prepare(cx);
            let field = rename_field(&context, &state, cx, 180.0);
            *editor_slot.borrow_mut() = Some(field_editor(
                cx,
                ids::rename_id(),
                &state.rename.as_ref().unwrap().buffer,
            ));
            let row_clicks = Rc::clone(&row_clicks);
            View::row()
                .width(240.0)
                .height(60.0)
                .on_click(move || row_clicks.set(row_clicks.get() + 1))
                .child(field)
                .into()
        };
        frame.build((240, 60), 1.0, 0.0, 0.0, None, build);
        frame.build((240, 60), 1.0, 0.05, 0.0, None, build);
        assert_eq!(
            editor_slot
                .borrow()
                .as_ref()
                .unwrap()
                .peek()
                .value()
                .selection
                .range(),
            0..5,
            "a newly focused rename selects its base name"
        );
        runtime.state.borrow_mut().rename.as_mut().unwrap().buffer = "bravo.txt".to_string();
        revision.update(|value| *value += 1);
        frame.build((240, 60), 1.0, 0.1, 0.0, None, build);
        let editor = editor_slot.borrow().clone().unwrap();
        assert_eq!(editor.peek().value().text, "bravo.txt");
        frame.handle(&Event::PointerPressed {
            pos: Point::new(2.0, 10.0),
            button: PointerButton::Primary,
        });
        frame.handle(&Event::PointerMoved {
            pos: Point::new(65.0, 10.0),
        });
        frame.build((240, 60), 1.0, 0.2, 0.0, None, build);
        assert!(
            !editor.peek().value().selection.is_collapsed(),
            "a rebuild must preserve the pointer selection"
        );
        frame.handle(&Event::PointerReleased {
            pos: Point::new(65.0, 10.0),
            button: PointerButton::Primary,
        });
        frame.handle(&Event::PointerPressed {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        });
        frame.handle(&Event::PointerReleased {
            pos: Point::new(10.0, 10.0),
            button: PointerButton::Primary,
        });
        assert_eq!(
            row_clicks.get(),
            0,
            "the containing row must not activate for field clicks"
        );
        frame.handle(&Event::Modifiers(Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        }));
        frame.handle(&Event::KeyPressed {
            key: Key::Char('a'),
        });
        frame.handle(&Event::Modifiers(Modifiers::NONE));
        frame.handle(&Event::Text("direct".into()));
        assert_eq!(
            runtime.state.borrow().rename.as_ref().unwrap().buffer,
            "direct"
        );
        frame.build((240, 60), 1.0, 0.3, 0.0, None, build);
        assert_eq!(editor.peek().value().text, "direct");
        frame.handle(&Event::Ime(ui_core::input::ime::ImeUpdate {
            preedit: Some(ui_core::input::ime::Preedit::new("中文", 6)),
            ..Default::default()
        }));
        frame.build((240, 60), 1.0, 0.4, 0.0, None, build);
        assert_eq!(editor.peek().preedit().unwrap().text, "中文");
        assert_eq!(
            runtime.state.borrow().rename.as_ref().unwrap().buffer,
            "direct"
        );
        frame.handle(&Event::Ime(ui_core::input::ime::ImeUpdate {
            commit: Some("中文".into()),
            ..Default::default()
        }));
        frame.build((240, 60), 1.0, 0.5, 0.0, None, build);
        assert_eq!(editor.peek().value().text, "direct中文");
        assert_eq!(
            runtime.state.borrow().rename.as_ref().unwrap().buffer,
            "direct中文"
        );
        frame.handle(&Event::KeyPressed { key: Key::Escape });
        assert!(
            runtime.state.borrow().rename.is_none(),
            "Escape must cancel the focused rename field"
        );
    }
}
