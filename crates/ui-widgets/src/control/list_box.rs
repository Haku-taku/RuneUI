//! Single-value options sharing ordinary and virtual collection behavior.

use std::collections::HashMap;
use std::rc::Rc;

use ui_core::EventHandler;
use ui_core::input::event::Semantics;
use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::view::{Callback, Role};
use ui_core::{
    Component, Cx, ElementRef, Focusability, Id, Identity, Interactive, Key, Keyed, Modifiers,
    NodeElement, ParentElement, RootAttributes, Signal, Styled, View,
};

use super::{Activation, ValueBinding, ValueRequest, activate_action};

/// A textual option shared by `ListBox` and `Select`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub(super) id: Id,
    pub(super) label: String,
    pub(super) disabled: bool,
}

impl SelectOption {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn id(&self) -> Id {
        self.id
    }
    pub fn label(&self) -> &str {
        &self.label
    }
}

pub(super) fn unique_options(options: impl IntoIterator<Item = SelectOption>) -> Vec<SelectOption> {
    let mut unique = Vec::new();
    let mut keys = std::collections::HashSet::new();
    for option in options {
        if !keys.insert(option.id) {
            log::warn!("Option list ignores a duplicate key: {:?}", option.id);
        } else {
            unique.push(option);
        }
    }
    unique
}

#[derive(Clone, Debug)]
pub(super) struct Options(Rc<OptionData>);

#[derive(Debug)]
struct OptionData {
    rows: Vec<SelectOption>,
    positions: HashMap<Id, usize>,
    eligible: Vec<Id>,
    eligible_positions: HashMap<Id, usize>,
    virtual_items: Option<Rc<super::VirtualItems>>,
}

impl PartialEq for Options {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0.rows == other.0.rows
    }
}

impl std::ops::Deref for Options {
    type Target = [SelectOption];
    fn deref(&self) -> &Self::Target {
        &self.0.rows
    }
}

impl Options {
    pub(super) fn virtual_items(&self) -> Option<Rc<super::VirtualItems>> {
        self.0.virtual_items.clone()
    }

    pub(super) fn new(options: impl IntoIterator<Item = SelectOption>) -> Self {
        let rows = unique_options(options);
        let eligible: Vec<_> = rows
            .iter()
            .filter(|row| !row.disabled)
            .map(|row| row.id)
            .collect();
        let virtual_items = match super::VirtualItems::new(rows.iter().map(|row| row.id)) {
            Ok(items) => Some(Rc::new(items)),
            Err(error) => {
                log::error!("option collection rejected: {error}");
                None
            }
        };
        Self(Rc::new(OptionData {
            positions: rows
                .iter()
                .enumerate()
                .map(|(index, row)| (row.id, index))
                .collect(),
            eligible_positions: eligible
                .iter()
                .enumerate()
                .map(|(index, key)| (*key, index))
                .collect(),
            rows,
            eligible,
            virtual_items,
        }))
    }

    fn eligible(&self, key: Id) -> bool {
        self.0.eligible_positions.contains_key(&key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FixedOptions {
    pub(super) height: f32,
    pub(super) gap: f32,
    pub(super) padding: f32,
}

impl FixedOptions {
    pub(super) fn viewport_size(self, count: usize) -> ui_core::layout::SizeClass {
        let extent = self.padding * 2.0
            + count as f32 * self.height
            + count.saturating_sub(1) as f32 * self.gap;
        ui_core::layout::SizeClass {
            height: ui_core::layout::AxisSize::sized(ui_core::layout::Len::Px(extent)),
            ..ui_core::layout::SizeClass::hug(0.0, 0.0)
        }
    }

    pub(super) fn new(height: f32, gap: f32, padding: f32) -> Option<Self> {
        match ui_core::layout::virtual_axis::FixedAxis::new(1, height, gap, padding, padding) {
            Ok(_) => Some(Self {
                height,
                gap,
                padding,
            }),
            Err(error) => {
                log::error!("option row geometry rejected: {error}");
                None
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Navigation {
    pub(super) active: Option<Id>,
    query: String,
    query_time: Option<f64>,
}

impl Navigation {
    pub(super) fn synchronize(&mut self, options: &Options, selected: Option<Id>) {
        let eligible = |key| options.eligible(key);
        self.active = self
            .active
            .filter(|key| eligible(*key))
            .or_else(|| selected.filter(|key| eligible(*key)))
            .or_else(|| options.0.eligible.first().copied());
    }

    pub(super) fn step(&mut self, options: &Options, command: &str) {
        let keys = &options.0.eligible;
        let position = self
            .active
            .and_then(|key| options.0.eligible_positions.get(&key).copied());
        self.active = match command {
            "ui.list-box.first" => keys.first().copied(),
            "ui.list-box.last" => keys.last().copied(),
            "ui.list-box.next" => position
                .and_then(|index| keys.get(index + 1))
                .copied()
                .or(self.active),
            "ui.list-box.previous" => position
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| keys.get(index))
                .copied()
                .or(self.active),
            _ => self.active,
        };
        self.query.clear();
    }

    fn search(&mut self, options: &Options, text: &str, now: f64) {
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
            .and_then(|key| options.0.positions.get(&key).copied());
        let start = if repeated {
            current.map_or(0, |index| index + 1)
        } else {
            current.unwrap_or(0)
        };
        if let Some(option) = (start..options.len())
            .chain(0..start.min(options.len()))
            .filter_map(|index| options.get(index))
            .find(|option| !option.disabled && option.label.to_lowercase().starts_with(&prefix))
        {
            self.active = Some(option.id);
        }
    }
}

/// A single-select list with a separate active option and one focus stop.
///
/// Arrows clamp at the ends; Home/End and typeahead browse without selecting.
/// Pointer, Space and Enter propose a value. Options cannot contain controls.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct ListBox {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    name: String,
    #[ui(events)]
    value: ValueBinding<Option<Id>>,
    options: Options,
    disabled: bool,
    read_only: bool,
    follows_focus: bool,
    fixed_rows: Option<FixedOptions>,
    scroll_height: Option<f32>,
    entry_at_last: bool,
}

impl ListBox {
    pub fn bound(
        name: impl Into<String>,
        selected: Signal<Option<Id>>,
        options: impl IntoIterator<Item = SelectOption>,
    ) -> Self {
        Self::with_binding(name.into(), ValueBinding::Bound(selected), options)
    }

    pub fn controlled(
        name: impl Into<String>,
        selected: Option<Id>,
        options: impl IntoIterator<Item = SelectOption>,
        request: impl Fn(ValueRequest<Option<Id>>) + 'static,
    ) -> Self {
        Self::with_binding(
            name.into(),
            ValueBinding::Controlled {
                value: selected,
                request: EventHandler::new(request),
            },
            options,
        )
    }

    fn with_binding(
        name: String,
        value: ValueBinding<Option<Id>>,
        options: impl IntoIterator<Item = SelectOption>,
    ) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            name,
            value,
            options: Options::new(options),
            disabled: false,
            read_only: false,
            follows_focus: false,
            fixed_rows: None,
            scroll_height: None,
            entry_at_last: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
    pub fn selection_follows_focus(mut self, enabled: bool) -> Self {
        self.follows_focus = enabled;
        self
    }

    /// Enter at the last eligible option, for a selector opened with Up.
    pub(super) fn entry_at_last(mut self, enabled: bool) -> Self {
        self.entry_at_last = enabled;
        self
    }

    /// Own a finite scrolling viewport with caller-supplied tight row geometry.
    pub fn virtualize_fixed_rows(mut self, height: f32, gap: f32, padding: f32) -> Self {
        self.fixed_rows = FixedOptions::new(height, gap, padding);
        self
    }

    /// Keep the border and focus ring fixed while the rows scroll inside them.
    pub fn scroll_height(mut self, height: f32) -> Self {
        self.scroll_height = (height.is_finite() && height > 0.0).then_some(height);
        self
    }

    pub(super) fn with_source(
        name: String,
        value: ValueBinding<Option<Id>>,
        options: Options,
    ) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            name,
            value,
            options,
            disabled: false,
            read_only: false,
            follows_focus: false,
            fixed_rows: None,
            scroll_height: None,
            entry_at_last: false,
        }
    }
}

impl Component for ListBox {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = self.value.get();
        let navigation = cx.use_signal(Id::str("ui-list-box/navigation"), Navigation::default);
        let focused = cx.focused_in_component();
        let entered = cx.use_signal(Id::str("ui-list-box/entered"), || false);
        let mut state = navigation.get();
        if !focused {
            state.active = selected;
            state.query.clear();
            state.query_time = None;
            if entered.peek() {
                entered.set(false);
            }
        }
        if self.entry_at_last && !entered.get() {
            state.active = self.options.0.eligible.last().copied().or(state.active);
            entered.set(true);
        }
        state.synchronize(&self.options, selected);
        if navigation.peek() != state {
            navigation.set(state.clone());
        }
        let active = state.active;
        let value = self.value.clone();
        let activation_state = navigation.clone();
        let read_only = self.read_only;
        let mut root = activate_action(
            RootAttributes::default()
                .class("ui-list-box")
                .role(Role::LIST_BOX)
                .accessible_name(self.name.clone())
                .unavailable(self.disabled)
                .focusability(Focusability::Sequential)
                .semantics(Semantics {
                    read_only: Some(read_only),
                    ..Default::default()
                }),
            true,
            true,
            "ui.list-box.accept",
            Callback::new(move |activation| {
                if !read_only && let Some(key) = activation_state.peek().active {
                    value.activate(activation, |_| Some(key));
                }
            }),
        );
        if self.fixed_rows.is_some() {
            root = root.class("ui-virtual-options");
        }
        for (key, command) in [
            (Key::Up, "ui.list-box.previous"),
            (Key::Down, "ui.list-box.next"),
            (Key::Home, "ui.list-box.first"),
            (Key::End, "ui.list-box.last"),
        ] {
            root = root.shortcut(KeyChord::new(key, Modifiers::NONE), ShortcutId(command));
        }
        let keyboard_navigation = navigation.clone();
        let options = self.options.clone();
        let keyboard_value = self.value.clone();
        let follows_focus = self.follows_focus;
        root = root.on(EventKind::Shortcut | EventKind::Text, move |event| {
            let mut state = keyboard_navigation.peek();
            match (event.shortcut, event.event) {
                (Some(ShortcutId(command)), _)
                    if matches!(
                        command,
                        "ui.list-box.previous"
                            | "ui.list-box.next"
                            | "ui.list-box.first"
                            | "ui.list-box.last"
                    ) =>
                {
                    state.step(&options, command)
                }
                (None, ui_core::Event::Text(text)) => state.search(&options, text, event.time),
                _ => return,
            }
            if follows_focus
                && !read_only
                && state.active != keyboard_navigation.peek().active
                && let Some(key) = state.active
            {
                keyboard_value.activate(
                    Activation {
                        origin: super::ActivationOrigin::Keyboard,
                        modifiers: event.modifiers,
                    },
                    |_| Some(key),
                );
            }
            keyboard_navigation.set(state);
            event.stop();
        });
        let reference = cx
            .use_signal(Id::str("ui-list-box/active-ref"), ElementRef::new)
            .get();
        if active.is_some() {
            root = root.active_descendant(&reference);
        }
        let previous = cx.use_signal(Id::str("ui-list-box/revealed"), || None::<Id>);
        if previous.peek() != active {
            if let Some(active) = active {
                cx.bring_into_view(cx.scope().with(("ui-list-box/option", active)));
            }
            previous.set(active);
        }
        let inputs = OptionRows {
            options: self.options.clone(),
            value: self.value.clone(),
            navigation: navigation.clone(),
            reference,
            scope: cx.scope(),
            read_only,
            focused,
            focus_visible: cx.focus_visible(),
        };
        let content = if let Some(geometry) = self.fixed_rows {
            let retained = cx.use_signal(Id::str("ui-list-box/virtual-source"), || {
                None::<(OptionRows, FixedOptions, super::VirtualList)>
            });
            let surface = match retained.get().filter(|(previous, previous_geometry, _)| {
                previous == &inputs && *previous_geometry == geometry
            }) {
                Some((_, _, surface)) => Ok(surface),
                None => inputs.virtual_list(geometry).inspect(|surface| {
                    retained.set(Some((inputs.clone(), geometry, surface.clone())))
                }),
            };
            let mut surface = match surface {
                Ok(surface) => surface,
                Err(error) => {
                    log::error!("virtual option list rejected: {error}");
                    return View::empty();
                }
            };
            if let Some(active) = active {
                surface = surface.pin(active);
            }
            View::from(
                surface
                    .size(geometry.viewport_size(self.options.len()))
                    .overscan(geometry.height * 2.0),
            )
        } else {
            let rows = ui_core::div().column().children(
                self.options
                    .iter()
                    .map(|option| inputs.row(option, selected, &state)),
            );
            match self.scroll_height {
                Some(height) => View::from(
                    ui_core::div().child(super::Scroll::vertical().max_height(height).child(rows)),
                ),
                None => rows.into(),
            }
        };
        View::from(OptionSurface {
            root,
            content: Rc::new(content),
        })
    }
}

#[derive(Clone, PartialEq)]
struct OptionRows {
    options: Options,
    value: ValueBinding<Option<Id>>,
    navigation: Signal<Navigation>,
    reference: ElementRef,
    scope: Id,
    read_only: bool,
    focused: bool,
    focus_visible: bool,
}

impl OptionRows {
    fn virtual_list(
        &self,
        geometry: FixedOptions,
    ) -> Result<super::VirtualList, ui_core::ViewportBuildError> {
        let items = self
            .options
            .0
            .virtual_items
            .clone()
            .ok_or(ui_core::ViewportBuildError::ContentUnavailable)?;
        let inputs = self.clone();
        super::VirtualList::new(items, geometry.height, move |index, _, constraints| {
            let inputs = inputs.clone();
            View::reactive(move |_| {
                let state = inputs.navigation.get();
                let Some(option) = inputs.options.get(index) else {
                    return View::empty();
                };
                inputs
                    .row(option, inputs.value.get(), &state)
                    .width(constraints.width)
                    .height(geometry.height)
                    .into()
            })
            .into()
        })
        .and_then(|list| list.gap(geometry.gap))
        .and_then(|list| list.padding(geometry.padding))
    }

    fn row(&self, option: &SelectOption, selected: Option<Id>, state: &Navigation) -> ui_core::Div {
        let key = option.id;
        let pointer_navigation = self.navigation.clone();
        let value = self.value.clone();
        let read_only = self.read_only;
        let mut root = ui_core::div()
            .class("ui-list-box-option")
            .role(Role::OPTION)
            .key(key)
            .node_id(self.scope.with(("ui-list-box/option", key)))
            .accessible_name(option.label.clone())
            .selected(selected == Some(key))
            .unavailable(option.disabled)
            .semantics(Semantics {
                selected: Some(selected == Some(key)),
                ..Default::default()
            })
            .class(if self.focused && state.active == Some(key) {
                "active-option"
            } else {
                "inactive-option"
            })
            .class(
                if self.focused && self.focus_visible && state.active == Some(key) {
                    "keyboard-active"
                } else {
                    "keyboard-inactive"
                },
            );
        if state.active == Some(key) {
            root = root.bind(&self.reference);
        }
        activate_action(
            root,
            false,
            false,
            "ui.list-box.option",
            Callback::new(move |activation| {
                pointer_navigation.update(|state| {
                    state.active = Some(key);
                    state.query.clear();
                });
                if !read_only {
                    value.activate(activation, |_| Some(key));
                }
            }),
        )
        .focusability(Focusability::None)
        .child(ui_core::text(option.label.clone()))
    }
}

#[derive(ui_core::Component)]
pub(super) struct OptionSurface {
    #[ui(root)]
    pub(super) root: RootAttributes,
    pub(super) content: Rc<View>,
}

impl PartialEq for OptionSurface {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root && Rc::ptr_eq(&self.content, &other.content)
    }
}

impl Component for OptionSurface {
    fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
        self.content.as_ref().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::Event;
    use ui_core::view::{FocusScope, InitialFocus};
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    #[test]
    fn option_navigation_repairs_removed_keys_and_cycles_search_with_injected_timeout() {
        let alpha = Id::str("alpha");
        let alpine = Id::str("alpine");
        let beta = Id::str("beta");
        let options = Options::new([
            SelectOption::new(alpha, "Alpha"),
            SelectOption::new(alpine, "Alpine"),
            SelectOption::new(beta, "Beta"),
        ]);
        let mut navigation = Navigation::default();
        navigation.synchronize(&options, Some(beta));
        navigation.search(&options, "a", 0.0);
        assert_eq!(navigation.active, Some(alpha));
        navigation.search(&options, "a", 0.1);
        assert_eq!(navigation.active, Some(alpine), "repeated letters cycle");
        navigation.search(&options, "b", 2.0);
        assert_eq!(
            navigation.active,
            Some(beta),
            "injected timeout starts a new query"
        );
        navigation.synchronize(
            &Options::new([options[0].clone(), options[1].clone()]),
            Some(beta),
        );
        assert_eq!(
            navigation.active,
            Some(alpha),
            "missing active and selected keys repair to first eligible"
        );
        navigation.step(&options, "ui.list-box.previous");
        assert_eq!(
            navigation.active,
            Some(alpha),
            "list navigation clamps rather than wraps"
        );
        navigation.synchronize(
            &Options::new([options[2].clone().disabled(true)]),
            Some(beta),
        );
        assert_eq!(
            navigation.active, None,
            "all disabled has no active descendant"
        );
    }

    #[test]
    fn list_box_browses_and_searches_without_changing_owner_until_acceptance() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        let first = Id::str("alpha");
        let last = Id::str("gamma");
        let selected = Signal::new(frame.signals(), Id::str("value"), || Some(first));
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(FocusScope::new().initial_focus(InitialFocus::First).child(
                        ListBox::bound(
                            "Options",
                            selected.clone(),
                            [
                                SelectOption::new(first, "Alpha"),
                                SelectOption::new(Id::str("beta"), "Beta").disabled(true),
                                SelectOption::new(last, "Gamma"),
                            ],
                        ),
                    ))
                    .into()
            });
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Down });
        assert_eq!(selected.get(), Some(first), "browsing is not selection");
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected.get(), Some(last), "disabled option is skipped");
        build(&mut frame, 0.1);
        frame.handle(&Event::Text("a".into()));
        assert_eq!(
            selected.get(),
            Some(last),
            "typeahead only moves active option"
        );
        frame.handle(&Event::KeyPressed { key: Key::Space });
        frame.handle(&Event::KeyReleased { key: Key::Space });
        assert_eq!(
            selected.get(),
            Some(first),
            "focused committed text reaches typeahead without a menu"
        );
    }

    #[test]
    fn scroll_height_puts_the_scrollport_inside_the_list_box() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            ui_core::SignalStore::shared(),
        );
        let selected = Signal::new(frame.signals(), Id::str("scrolling-value"), || None);
        let list = ListBox::bound(
            "Options",
            selected,
            (0..30usize).map(|index| SelectOption::new(Id::of(index), format!("Item {index}"))),
        )
        .scroll_height(120.0);
        frame.build((400, 300), 1.0, 0.0, 0.0, None, |_| {
            View::column().child(list.clone()).into()
        });
        let inspector = frame.inspect();
        let list_box = inspector
            .elements()
            .find(|element| {
                element
                    .style()
                    .is_some_and(|style| style.role == Some(Role::LIST_BOX))
            })
            .expect("the list box root")
            .id();
        let scroll = inspector
            .elements()
            .find(|element| {
                element.style().is_some_and(|style| {
                    style
                        .classes
                        .contains(&ui_core::view::Class::str("ui-scroll"))
                })
            })
            .expect("the list box's own scrollport");
        assert_eq!(
            scroll.parent(),
            Some(list_box),
            "the border must stay outside the scrolling content"
        );
    }

    #[test]
    fn virtual_options_bound_mounts_and_reveal_distant_active_keys_before_acceptance() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            ui_core::SignalStore::shared(),
        );
        let selected = Signal::new(frame.signals(), Id::str("selection"), || None);
        let list = ListBox::bound(
            "Options",
            selected.clone(),
            (0..1000usize).map(|index| SelectOption::new(Id::of(index), format!("Item {index}"))),
        )
        .virtualize_fixed_rows(28.0, 2.0, 4.0)
        .height(180.0);
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(
                        FocusScope::new()
                            .initial_focus(InitialFocus::First)
                            .child(list.clone()),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        assert!(frame.node_count() < 100, "mount count follows the viewport");
        frame.handle(&Event::KeyPressed { key: Key::End });
        build(&mut frame, 0.1);
        assert_eq!(selected.get(), None, "distant browsing does not select");
        assert!(frame.node_count() < 100, "reveal does not mount the prefix");
        let viewport = frame
            .inspect()
            .scopes()
            .find_map(|scope| scope.lazy_viewport())
            .unwrap();
        assert_eq!(viewport.failure, None);
        let snapshot = viewport.snapshot.unwrap();
        assert!(snapshot.applied_offset.y <= 29974.0);
        assert!(snapshot.applied_offset.y + snapshot.size.h >= 30002.0);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected.get(), Some(Id::of(999usize)));
        frame.handle(&Event::KeyPressed { key: Key::Home });
        build(&mut frame, 0.2);
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        assert_eq!(selected.get(), Some(Id::of(0usize)));
    }
}
