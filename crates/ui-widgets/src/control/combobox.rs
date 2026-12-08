//! Editable option selection with one caller-owned text editor.

use std::rc::Rc;

use super::list_box::{FixedOptions, Navigation, OptionSurface, Options};
use super::{Activation, ActivationOrigin, Scroll, SelectOption, ValueBinding, ValueRequest};
use ui_core::EventHandler;
use ui_core::input::edit::TextEditor;
use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::view::{Callback, InitialFocus, Popup, RestoreFocus, Role};
use ui_core::{
    Component, ComponentDefinition, Cx, ElementRef, Focusability, Id, Identity, Interactive, Key,
    Keyed, Modifiers, NodeElement, ParentElement, RootAttributes, Signal, Styled, TextInput, View,
};

#[derive(Clone, Debug, Default, PartialEq)]
struct Session {
    open: bool,
    navigation: Navigation,
}

/// An editable single-value selector with independent query and selection.
///
/// Options are synchronous caller-provided suggestions, already filtered by the
/// owner. Acceptance proposes a key without replacing the query: the owner may
/// accept, reject or update the editor explicitly. IME and editing stay in TextInput.
#[derive(
    Clone, PartialEq, ui_core::Styled, ui_core::NodeElement, ui_core::Interactive, ui_core::Keyed,
)]
pub struct Combobox {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    name: String,
    placeholder: String,
    editor: Signal<TextEditor>,
    #[ui(events)]
    value: ValueBinding<Option<Id>>,
    options: super::list_box::Options,
    disabled: bool,
    read_only: bool,
    fixed_rows: Option<FixedOptions>,
}

impl Combobox {
    pub fn bound(
        name: impl Into<String>,
        editor: Signal<TextEditor>,
        selected: Signal<Option<Id>>,
        options: impl IntoIterator<Item = SelectOption>,
    ) -> Self {
        Self::with_binding(name.into(), editor, ValueBinding::Bound(selected), options)
    }

    pub fn controlled(
        name: impl Into<String>,
        editor: Signal<TextEditor>,
        selected: Option<Id>,
        options: impl IntoIterator<Item = SelectOption>,
        request: impl Fn(ValueRequest<Option<Id>>) + 'static,
    ) -> Self {
        Self::with_binding(
            name.into(),
            editor,
            ValueBinding::Controlled {
                value: selected,
                request: EventHandler::new(request),
            },
            options,
        )
    }

    fn with_binding(
        name: String,
        editor: Signal<TextEditor>,
        value: ValueBinding<Option<Id>>,
        options: impl IntoIterator<Item = SelectOption>,
    ) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            name,
            placeholder: String::new(),
            editor,
            value,
            options: super::list_box::Options::new(options),
            disabled: false,
            read_only: false,
            fixed_rows: None,
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Use caller-supplied row geometry in a single finite scrolling popup.
    pub fn virtualize_fixed_rows(mut self, height: f32, gap: f32, padding: f32) -> Self {
        self.fixed_rows = FixedOptions::new(height, gap, padding);
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
}

// Public field attributes belong to the editor, not the layout/anchor container.
impl ComponentDefinition for Combobox {
    fn prepare_events(&self, bindings: &mut ui_core::EventBindings) -> Option<Self> {
        let mut candidate = self.clone();
        candidate.value = ui_core::EventProps::bind_events(&self.value, bindings, Id::str("value"));
        Some(candidate)
    }

    fn same_view(&self, other: &Self) -> bool {
        self.root == other.root
            && self.identity == other.identity
            && self.name == other.name
            && self.placeholder == other.placeholder
            && self.editor == other.editor
            && ui_core::EventProps::same_view(&self.value, &other.value)
            && self.options == other.options
            && self.disabled == other.disabled
            && self.read_only == other.read_only
            && self.fixed_rows == other.fixed_rows
    }

    fn identity(&self) -> Identity {
        self.identity.clone()
    }
}

#[derive(PartialEq, ui_core::Component)]
struct ComboEditor {
    #[ui(root)]
    root: RootAttributes,
    input: TextInput,
}

impl Component for ComboEditor {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        self.input.clone()
    }
}

impl Component for Combobox {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let session = cx.use_signal(Id::str("ui-combobox/session"), Session::default);
        let anchor = cx
            .use_signal(Id::str("ui-combobox/anchor"), ElementRef::new)
            .get();
        let list = cx
            .use_signal(Id::str("ui-combobox/list"), ElementRef::new)
            .get();
        let focused = cx.focused_in_component();
        let selected = self.value.get();
        let query = self.editor.with(|editor| editor.value().text.clone());
        let mut state = session.get();
        let unavailable = self.disabled || self.root.is_disabled() || cx.inherited_disabled();
        if unavailable || self.read_only || !focused {
            state.open = false;
        }
        let had_active = state.navigation.active.is_some();
        state.navigation.synchronize(&self.options, selected);
        if !had_active || !state.open {
            state.navigation.active = None;
        }
        if session.peek() != state {
            session.set(state.clone());
        }
        let expanded = state.open;
        let input_session = session.clone();
        let mut input = TextInput::new()
            .editor(self.editor.clone())
            .placeholder(self.placeholder.clone())
            .read_only(self.read_only)
            .disabled(self.disabled)
            .class("ui-text-field")
            .class("ui-combobox")
            .role(Role::COMBOBOX)
            .accessible_name(self.name.clone())
            .expanded(expanded)
            .has_popup(Role::LIST_BOX)
            .controls(&list)
            .on_input(move |_| {
                input_session.update(|state| {
                    state.open = true;
                    state.navigation = Navigation::default();
                })
            });
        for (key, command) in [
            (Key::Down, "ui.combobox.next"),
            (Key::Up, "ui.combobox.previous"),
            (Key::Enter, "ui.combobox.accept"),
            (Key::Tab, "ui.combobox.tab"),
        ] {
            input = input.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
        }
        input = input.shortcut(
            KeyChord::new(
                Key::Tab,
                Modifiers {
                    shift: true,
                    ..Modifiers::NONE
                },
            ),
            ShortcutId("ui.combobox.tab"),
        );
        for key in [Key::Left, Key::Right, Key::Home, Key::End] {
            for shift in [false, true] {
                input = input.shortcut(
                    KeyChord::new(
                        key,
                        Modifiers {
                            shift,
                            ..Modifiers::NONE
                        },
                    ),
                    ShortcutId("ui.combobox.edit"),
                );
            }
        }
        let keyboard = session.clone();
        let options = self.options.clone();
        let value = self.value.clone();
        let read_only = self.read_only;
        let query_editor = self.editor.clone();
        let candidate_query = query.clone();
        input = input.on(EventKind::Shortcut, move |event| {
            let Some(ShortcutId(command)) = event.shortcut else {
                return;
            };
            if !matches!(
                command,
                "ui.combobox.next"
                    | "ui.combobox.previous"
                    | "ui.combobox.accept"
                    | "ui.combobox.tab"
                    | "ui.combobox.edit"
            ) {
                return;
            }
            if command == "ui.combobox.edit" {
                keyboard.update(|state| state.navigation.active = None);
                event.set_command_result(ui_core::CommandResult::Continue);
                return;
            }
            if command == "ui.combobox.tab" {
                keyboard.update(|state| state.open = false);
                event.set_command_result(ui_core::CommandResult::Continue);
                return;
            }
            if read_only {
                event.set_command_result(ui_core::CommandResult::Continue);
                return;
            }
            if query_editor.with(|editor| editor.value().text != candidate_query) {
                event.set_command_result(ui_core::CommandResult::Disabled);
                return;
            }
            let mut state = keyboard.peek();
            if command == "ui.combobox.accept" {
                if !state.open {
                    event.set_command_result(ui_core::CommandResult::Continue);
                    return;
                }
                if !matches!(event.event, ui_core::Event::KeyRepeated { .. })
                    && let Some(key) = state.navigation.active
                    && options
                        .iter()
                        .any(|option| option.id == key && !option.disabled)
                {
                    value.activate(
                        Activation {
                            origin: ActivationOrigin::Keyboard,
                            modifiers: event.modifiers,
                        },
                        |_| Some(key),
                    );
                }
                state.open = false;
            } else {
                if state.open && state.navigation.active.is_some() {
                    state.navigation.step(
                        &options,
                        if command == "ui.combobox.next" {
                            "ui.list-box.next"
                        } else {
                            "ui.list-box.previous"
                        },
                    );
                } else {
                    state.navigation.step(
                        &options,
                        if command == "ui.combobox.previous" {
                            "ui.list-box.last"
                        } else {
                            "ui.list-box.first"
                        },
                    );
                }
                state.open = true;
            }
            keyboard.set(state);
            event.stop();
        });
        let reference = cx
            .use_signal(Id::str("ui-combobox/active-ref"), ElementRef::new)
            .get();
        let revealed = expanded.then_some(state.navigation.active).flatten();
        let previous = cx.use_signal(Id::str("ui-combobox/revealed"), || None::<Id>);
        if revealed.is_some() {
            input = input.active_descendant(&reference);
        }
        if previous.peek() != revealed {
            if let Some(key) = revealed {
                cx.bring_into_view(cx.scope().with(("ui-combobox/option", key)));
            }
            previous.set(revealed);
        }
        let mut root = ui_core::div()
            .column()
            .bind(&anchor)
            .unavailable(unavailable)
            .child(ComboEditor {
                root: self.root.clone(),
                input,
            });
        if expanded {
            let inputs = ComboRows {
                options: self.options.clone(),
                value: self.value.clone(),
                session: session.clone(),
                editor: self.editor.clone(),
                query,
                reference,
                scope: cx.scope(),
                read_only,
            };
            let mut attributes = RootAttributes::default()
                .bind(&list)
                .class("ui-list-box")
                .role(Role::LIST_BOX)
                .accessible_name(self.name.clone());
            if self.fixed_rows.is_some() {
                attributes = attributes.class("ui-virtual-options");
            }
            let content = if let Some(geometry) = self.fixed_rows {
                let retained = cx.use_signal(Id::str("ui-combobox/virtual-source"), || {
                    None::<(ComboRows, FixedOptions, super::VirtualList)>
                });
                let surface = match retained.get().filter(|(previous, previous_geometry, _)| {
                    previous == &inputs && *previous_geometry == geometry
                }) {
                    Some((_, _, surface)) => Ok(surface),
                    None => inputs.virtual_list(geometry).inspect(|surface| {
                        retained.set(Some((inputs.clone(), geometry, surface.clone())))
                    }),
                };
                match surface {
                    Ok(mut surface) => {
                        if let Some(key) = state.navigation.active {
                            surface = surface.pin(key);
                        }
                        View::from(
                            surface
                                .size(geometry.viewport_size(self.options.len()))
                                .overscan(geometry.height * 2.0),
                        )
                    }
                    Err(error) => {
                        log::error!("virtual combobox options rejected: {error}");
                        View::empty()
                    }
                }
            } else {
                View::from(
                    ui_core::div()
                        .column()
                        .children(self.options.iter().map(|option| inputs.row(option, &state))),
                )
            };
            let candidates = OptionSurface {
                root: attributes,
                content: Rc::new(content),
            };
            let candidates = if self.fixed_rows.is_some() {
                View::from(candidates)
            } else {
                View::from(Scroll::vertical().child(candidates))
            };
            root = root.child(
                Popup::new(&anchor)
                    .key("ui-combobox-popup")
                    .class("ui-select-popup")
                    .constrain_to_bounds(true)
                    .initial_focus(InitialFocus::None)
                    .restore_focus(RestoreFocus::None)
                    .retain_pointer_focus(true)
                    .dismiss_on_anchor_press(false)
                    .on_dismiss(Callback::new(move |_| {
                        session.update(|state| state.open = false)
                    }))
                    .child(candidates),
            );
        }
        root
    }
}

#[derive(Clone, PartialEq)]
struct ComboRows {
    options: Options,
    value: ValueBinding<Option<Id>>,
    session: Signal<Session>,
    editor: Signal<TextEditor>,
    query: String,
    reference: ElementRef,
    scope: Id,
    read_only: bool,
}

impl ComboRows {
    fn virtual_list(
        &self,
        geometry: FixedOptions,
    ) -> Result<super::VirtualList, ui_core::ViewportBuildError> {
        let items = self
            .options
            .virtual_items()
            .ok_or(ui_core::ViewportBuildError::ContentUnavailable)?;
        let inputs = self.clone();
        super::VirtualList::new(items, geometry.height, move |index, _, constraints| {
            let inputs = inputs.clone();
            View::reactive(move |_| {
                let state = inputs.session.get();
                let Some(option) = inputs.options.get(index) else {
                    return View::empty();
                };
                inputs
                    .row(option, &state)
                    .width(constraints.width)
                    .height(geometry.height)
                    .into()
            })
            .into()
        })
        .and_then(|list| list.gap(geometry.gap))
        .and_then(|list| list.padding(geometry.padding))
    }

    fn row(&self, option: &SelectOption, state: &Session) -> ui_core::Div {
        let key = option.id;
        let clicked = self.session.clone();
        let value = self.value.clone();
        let editor = self.editor.clone();
        let query = self.query.clone();
        let read_only = self.read_only;
        let active = state.navigation.active == Some(key);
        let mut row = ui_core::div()
            .key(key)
            .node_id(self.scope.with(("ui-combobox/option", key)))
            .class("ui-list-box-option")
            .role(Role::OPTION)
            .accessible_name(option.label.clone())
            .selected(active)
            .semantics(ui_core::input::event::Semantics {
                selected: Some(active),
                ..Default::default()
            })
            .class(if active {
                "active-option"
            } else {
                "inactive-option"
            })
            .unavailable(option.disabled);
        if active {
            row = row.bind(&self.reference);
        }
        super::activate_action(
            row,
            false,
            false,
            "ui.combobox.option",
            Callback::new(move |activation| {
                if !read_only && editor.with(|editor| editor.value().text == query) {
                    value.activate(activation, |_| Some(key));
                    clicked.update(|state| state.open = false);
                }
            }),
        )
        .focusability(Focusability::None)
        .child(ui_core::text(option.label.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::view::FocusScope;
    use ui_core::{Event, Preedit};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    impl Combobox {
        fn with_virtual_test_mode(self, enabled: bool) -> Self {
            if enabled {
                self.virtualize_fixed_rows(28.0, 2.0, 4.0)
            } else {
                self
            }
        }
    }

    #[test]
    fn combobox_keeps_editor_composition_and_separates_query_from_rejected_selection() {
        for virtualized in [false, true] {
            let mut frame = TemplateFrame::with_text(
                Rc::new(RefCell::new(TextPass::new())),
                Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
            );
            let editor = Signal::new(frame.signals(), Id::str("editor"), || TextEditor::new(""));
            let proposals = Rc::new(RefCell::new(Vec::new()));
            let target = ElementRef::new();
            let read_only = Signal::new(frame.signals(), Id::str("read-only"), || false);
            let unavailable = Signal::new(frame.signals(), Id::str("unavailable"), || false);
            let build = |frame: &mut TemplateFrame, time| {
                let proposals = proposals.clone();
                frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                    ui_core::div()
                        .column()
                        .child(
                            FocusScope::new()
                                .initial_focus(InitialFocus::Target(target.clone()))
                                .child(
                                    Combobox::controlled(
                                        "Options",
                                        editor.clone(),
                                        None,
                                        [
                                            SelectOption::new(Id::str("first"), "First"),
                                            SelectOption::new(Id::str("disabled"), "Disabled")
                                                .disabled(true),
                                            SelectOption::new(Id::str("last"), "Last"),
                                        ],
                                        move |request| proposals.borrow_mut().push(request),
                                    )
                                    .with_virtual_test_mode(virtualized)
                                    .bind(&target)
                                    .read_only(read_only.get())
                                    .unavailable(unavailable.get()),
                                )
                                .child(super::super::Button::new("Next").on_click(|| {})),
                        )
                        .into()
                });
            };
            build(&mut frame, 0.0);
            frame.handle(&Event::Text("query".into()));
            build(&mut frame, 0.1);
            frame.handle(&Event::KeyPressed { key: Key::Enter });
            assert!(
                proposals.borrow().is_empty(),
                "typing does not automatically select a suggestion"
            );
            frame.handle(&Event::KeyPressed { key: Key::Down });
            build(&mut frame, 0.15);
            frame.handle(&Event::Preedit(Some(Preedit::new("候选", 6))));
            frame.handle(&Event::KeyPressed { key: Key::Down });
            frame.handle(&Event::KeyPressed { key: Key::Enter });
            assert!(
                proposals.borrow().is_empty(),
                "composition owns candidate keys"
            );
            assert!(editor.with(|editor| editor.preedit().is_some()));
            frame.handle(&Event::Preedit(None));
            frame.handle(&Event::KeyPressed { key: Key::Down });
            frame.handle(&Event::KeyPressed { key: Key::Down });
            frame.handle(&Event::KeyPressed { key: Key::Enter });
            assert_eq!(proposals.borrow().len(), 1, "one owner proposal");
            assert_eq!(proposals.borrow()[0].before, None);
            assert_eq!(proposals.borrow()[0].proposed, Some(Id::str("last")));
            assert_eq!(
                editor.with(|editor| editor.value().text.clone()),
                "query",
                "rejection cannot replace the caller's query"
            );
            build(&mut frame, 0.2);
            frame.handle(&Event::Modifiers(Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            }));
            frame.handle(&Event::KeyPressed {
                key: Key::Char('a'),
            });
            frame.handle(&Event::Modifiers(Modifiers::NONE));
            frame.handle(&Event::Text("replacement".into()));
            frame.handle(&Event::KeyPressed { key: Key::Down });
            frame.handle(&Event::KeyPressed { key: Key::Enter });
            assert_eq!(
                proposals.borrow().len(),
                1,
                "changed query cannot accept suggestions from the previous snapshot"
            );
            assert_eq!(
                editor.with(|editor| editor.value().text.clone()),
                "replacement",
                "editing commands still belong to the same bound editor"
            );
            build(&mut frame, 0.3);
            frame.handle(&Event::KeyPressed { key: Key::Tab });
            build(&mut frame, 0.4);
            frame.handle(&Event::Text("lost".into()));
            assert_eq!(
                editor.with(|editor| editor.value().text.clone()),
                "replacement",
                "Tab exits rather than trapping focus in suggestions"
            );
            frame.handle(&Event::Modifiers(Modifiers {
                shift: true,
                ..Modifiers::NONE
            }));
            frame.handle(&Event::KeyPressed { key: Key::Tab });
            frame.handle(&Event::Modifiers(Modifiers::NONE));
            read_only.set(true);
            build(&mut frame, 0.5);
            frame.handle(&Event::KeyPressed { key: Key::Down });
            frame.handle(&Event::KeyPressed { key: Key::Enter });
            frame.handle(&Event::Text("blocked".into()));
            assert_eq!(
                proposals.borrow().len(),
                1,
                "read-only blocks selection writes"
            );
            assert_eq!(
                editor.with(|editor| editor.value().text.clone()),
                "replacement"
            );
            read_only.set(false);
            build(&mut frame, 0.6);
            frame.handle(&Event::KeyPressed { key: Key::Down });
            build(&mut frame, 0.7);
            assert!(frame.inspect().elements().any(|element| {
                element
                    .style()
                    .is_some_and(|style| style.role == Some(Role::LIST_BOX))
            }));
            if virtualized {
                let mut frame = TemplateFrame::with_text(
                    Rc::new(RefCell::new(TextPass::new())),
                    ui_core::SignalStore::shared(),
                );
                frame.set_style_pass(
                    Some(Rc::new(ui_platform::CssStyleResolver::new())),
                    Some(ui_platform::style_pass::root_style_env(
                        None,
                        Some(&super::super::style::style_env()),
                    )),
                );
                let editor = Signal::new(frame.signals(), Id::str("large-editor"), || {
                    TextEditor::new("")
                });
                let target = ElementRef::new();
                let large = Combobox::controlled(
                    "Large options",
                    editor.clone(),
                    None,
                    (0..1000usize)
                        .map(|index| SelectOption::new(Id::of(index), format!("Item {index}"))),
                    {
                        let proposals = proposals.clone();
                        move |request| proposals.borrow_mut().push(request)
                    },
                )
                .virtualize_fixed_rows(28.0, 2.0, 4.0)
                .bind(&target)
                .width(200.0)
                .height(32.0);
                let large_build = |frame: &mut TemplateFrame, time| {
                    frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                        View::column()
                            .child(
                                FocusScope::new()
                                    .initial_focus(InitialFocus::Target(target.clone()))
                                    .child(large.clone()),
                            )
                            .into()
                    });
                };
                large_build(&mut frame, 0.71);
                frame.handle(&Event::KeyPressed { key: Key::Escape });
                large_build(&mut frame, 0.72);
                frame.handle(&Event::KeyPressed { key: Key::Up });
                large_build(&mut frame, 0.73);
                assert!(
                    frame.node_count() < 120,
                    "distant candidates have bounded mounts"
                );
                let viewport = frame
                    .inspect()
                    .scopes()
                    .find_map(|scope| scope.lazy_viewport())
                    .unwrap();
                assert_eq!(viewport.failure, None);
                let snapshot = viewport.snapshot.unwrap();
                assert!(snapshot.applied_offset.y + snapshot.size.h >= 30002.0);
                frame.handle(&Event::KeyPressed { key: Key::Enter });
                assert_eq!(
                    proposals.borrow().last().unwrap().proposed,
                    Some(Id::of(999usize))
                );
            }
            unavailable.set(true);
            build(&mut frame, 0.8);
            assert!(
                !frame.inspect().elements().any(|element| element
                    .style()
                    .is_some_and(|style| style.role == Some(Role::LIST_BOX))),
                "public input availability also removes sibling candidates"
            );
        }
    }
}
