//! A closed single-value selector composed with ListBox and Popup.

use super::{Button, ListBox, SelectOption, ValueBinding, ValueRequest};
use ui_core::EventHandler;
use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::layout::Presentation;
use ui_core::view::{Callback, InitialFocus, Popup, Role};
use ui_core::{
    Component, Cx, ElementRef, Id, Identity, Interactive, Key, Keyed, Modifiers, NodeElement,
    ParentElement, RootAttributes, Signal, View,
};

/// A single-value selector with a caller-owned stable option key.
///
/// Opening and browsing never changes the value. Selection requests close the
/// popup even when a controlled owner rejects them; Escape keeps the value.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Select {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    name: String,
    placeholder: String,
    #[ui(events)]
    value: ValueBinding<Option<Id>>,
    options: super::list_box::Options,
    disabled: bool,
    read_only: bool,
    presentation: Presentation,
    fixed_rows: Option<super::list_box::FixedOptions>,
}

impl Select {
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
            placeholder: String::new(),
            value,
            options: super::list_box::Options::new(options),
            disabled: false,
            read_only: false,
            presentation: Presentation::Parent,
            fixed_rows: None,
        }
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
    /// Prefer a presentation, with host-capability fallback and surface inheritance.
    pub fn prefer_presentation(mut self, presentation: Presentation) -> Self {
        self.presentation = presentation;
        self
    }

    /// Compatibility spelling for [`Self::prefer_presentation`].
    pub fn presentation(self, presentation: Presentation) -> Self {
        self.prefer_presentation(presentation)
    }

    /// Use caller-supplied row geometry in a single finite scrolling popup.
    pub fn virtualize_fixed_rows(mut self, height: f32, gap: f32, padding: f32) -> Self {
        self.fixed_rows = super::list_box::FixedOptions::new(height, gap, padding);
        self
    }
}

impl Component for Select {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = self.value.get();
        let opened = cx.use_signal(Id::str("ui-select/open"), || false);
        let internal_trigger = cx
            .use_signal(Id::str("ui-select/trigger"), ElementRef::new)
            .get();
        let trigger = self.root.reference().cloned().unwrap_or(internal_trigger);
        let list = cx
            .use_signal(Id::str("ui-select/list"), ElementRef::new)
            .get();
        let expanded = opened.get() && !self.disabled && !self.read_only;
        let entry_last = cx.use_signal(Id::str("ui-select/entry-last"), || false);
        if !expanded && opened.peek() {
            opened.set(false);
        }
        let text = self
            .options
            .iter()
            .find(|option| Some(option.id) == selected)
            .map_or_else(|| self.placeholder.clone(), |option| option.label.clone());
        let toggle = opened.clone();
        let click_entry = entry_last.clone();
        let keyboard = opened.clone();
        let keyboard_entry = entry_last.clone();
        let unavailable = self.disabled;
        let read_only = self.read_only;
        let mut button = Button::new("")
            .bind(&trigger)
            .class("ui-select")
            .class(if expanded { "expanded" } else { "collapsed" })
            .accessible_name(self.name.clone())
            .role(Role::COMBOBOX)
            .controls(&list)
            .has_popup(Role::LIST_BOX)
            .expanded(expanded)
            .semantics(ui_core::input::event::Semantics {
                read_only: Some(read_only),
                ..Default::default()
            })
            .disabled(unavailable)
            .on_click(move || {
                if !read_only {
                    click_entry.set(false);
                    toggle.set(!expanded);
                }
            })
            .child(ui_core::text(text))
            .child(
                super::Icon::glyph("expand_more", super::IconSet::Outlined)
                    .size(18.0)
                    .view()
                    .class("ui-select-indicator"),
            );
        for key in [Key::Down, Key::Up] {
            button = button.shortcut(
                KeyChord::new(key, Modifiers::NONE),
                ShortcutId("ui.select.open"),
            );
        }
        button = button.on(EventKind::Shortcut, move |event| {
            if event.shortcut == Some(ShortcutId("ui.select.open")) {
                if !read_only {
                    keyboard_entry.set(matches!(
                        event.event,
                        ui_core::Event::KeyPressed { key: Key::Up }
                    ));
                    keyboard.set(true);
                }
                event.stop();
            }
        });
        if expanded {
            let value = self.value.clone();
            let close = opened.clone();
            let mut listbox = ListBox::with_source(
                self.name.clone(),
                ValueBinding::Controlled {
                    value: selected,
                    request: EventHandler::new(move |request: ValueRequest<Option<Id>>| {
                        value.activate(request.activation, |_| request.proposed);
                        close.set(false);
                    }),
                },
                self.options.clone(),
            )
            .bind(&list)
            .class("ui-select-options")
            .entry_at_last(entry_last.get());
            let content = if let Some(geometry) = self.fixed_rows {
                listbox =
                    listbox.virtualize_fixed_rows(geometry.height, geometry.gap, geometry.padding);
                View::from(listbox)
            } else {
                View::from(super::Scroll::vertical().child(listbox))
            };
            button = button.child(
                Popup::menu(&trigger)
                    .key("ui-select-popup")
                    .menu_navigation(ui_core::view::MenuNavigation::ActiveItem)
                    .class("ui-select-popup")
                    .constrain_to_bounds(true)
                    .presentation(self.presentation)
                    .initial_focus(InitialFocus::Target(list))
                    .on_dismiss(Callback::new(move |_| opened.set(false)))
                    .child(content),
            );
        }
        button
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use ui_core::Event;
    use ui_core::view::FocusScope;
    use ui_platform::{TextPass, template_frame::TemplateFrame};

    impl Select {
        fn with_virtual_test_mode(self, enabled: bool) -> Self {
            if enabled {
                self.virtualize_fixed_rows(28.0, 2.0, 4.0)
            } else {
                self
            }
        }
    }

    #[test]
    fn select_escape_retains_value_and_acceptance_restores_the_same_trigger() {
        for virtualized in [false, true] {
            let mut frame = TemplateFrame::with_text(
                Rc::new(RefCell::new(TextPass::new())),
                Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
            );
            frame.set_style_pass(
                Some(Rc::new(ui_platform::CssStyleResolver::new())),
                Some(ui_platform::style_pass::root_style_env(
                    None,
                    Some(&super::super::style::style_env()),
                )),
            );
            let first = Id::str("first");
            let last = Id::str("last");
            let selected = Signal::new(frame.signals(), Id::str("value"), || Some(first));
            let target = ElementRef::new();
            let build = |frame: &mut TemplateFrame, time| {
                frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                    View::column()
                        .child(
                            FocusScope::new()
                                .initial_focus(InitialFocus::Target(target.clone()))
                                .child(
                                    Select::bound(
                                        "Options",
                                        selected.clone(),
                                        std::iter::once(SelectOption::new(first, "First"))
                                            .chain((0..if virtualized { 1000 } else { 0 }).map(
                                                |index| {
                                                    SelectOption::new(
                                                        Id::of(index),
                                                        format!("Item {index}"),
                                                    )
                                                },
                                            ))
                                            .chain(std::iter::once(SelectOption::new(
                                                last, "Last",
                                            ))),
                                    )
                                    .with_virtual_test_mode(virtualized)
                                    .bind(&target),
                                ),
                        )
                        .into()
                });
            };
            build(&mut frame, 0.0);
            frame.handle(&Event::KeyPressed { key: Key::Down });
            build(&mut frame, 0.1);
            frame.handle(&Event::KeyPressed { key: Key::Escape });
            build(&mut frame, 0.2);
            assert_eq!(
                selected.get(),
                Some(first),
                "cancellation keeps owner value"
            );
            frame.handle(&Event::KeyPressed { key: Key::Down });
            build(&mut frame, 0.3);
            frame.handle(&Event::KeyPressed { key: Key::End });
            build(&mut frame, 0.35);
            if virtualized {
                assert!(
                    frame.node_count() < 120,
                    "popup mounts only the current window"
                );
                let viewport = frame
                    .inspect()
                    .scopes()
                    .find_map(|scope| scope.lazy_viewport())
                    .unwrap();
                assert_eq!(viewport.failure, None);
                let snapshot = viewport.snapshot.unwrap();
                assert!(snapshot.applied_offset.y + snapshot.size.h >= 30062.0);
            }
            frame.handle(&Event::KeyPressed { key: Key::Enter });
            build(&mut frame, 0.4);
            assert_eq!(selected.get(), Some(last), "confirmation writes value");
            frame.handle(&Event::KeyPressed { key: Key::Up });
            build(&mut frame, 0.5);
            frame.handle(&Event::KeyPressed { key: Key::Home });
            frame.handle(&Event::KeyPressed { key: Key::Enter });
            assert_eq!(
                selected.get(),
                Some(first),
                "restored trigger can reopen the selector"
            );
        }
    }

    #[test]
    fn select_up_opens_at_the_last_option_without_selecting_it_first() {
        let mut frame = TemplateFrame::with_text(
            Rc::new(RefCell::new(TextPass::new())),
            Rc::new(RefCell::new(ui_core::reactive::signal::SignalStore::new())),
        );
        frame.set_style_pass(
            Some(Rc::new(ui_platform::CssStyleResolver::new())),
            Some(ui_platform::style_pass::root_style_env(
                None,
                Some(&super::super::style::style_env()),
            )),
        );
        let first = Id::str("first");
        let last = Id::str("last");
        let selected = Signal::new(frame.signals(), Id::str("up-value"), || Some(first));
        let target = ElementRef::new();
        let build = |frame: &mut TemplateFrame, time| {
            frame.build((400, 300), 1.0, time, 0.0, None, |_| {
                View::column()
                    .child(
                        FocusScope::new()
                            .initial_focus(InitialFocus::Target(target.clone()))
                            .child(
                                Select::bound(
                                    "Options",
                                    selected.clone(),
                                    [
                                        SelectOption::new(first, "First"),
                                        SelectOption::new(last, "Last"),
                                    ],
                                )
                                .bind(&target),
                            ),
                    )
                    .into()
            });
        };
        build(&mut frame, 0.0);
        frame.handle(&Event::KeyPressed { key: Key::Up });
        build(&mut frame, 0.1);
        assert_eq!(
            selected.get(),
            Some(first),
            "opening at the last option does not select it"
        );
        frame.handle(&Event::KeyPressed { key: Key::Enter });
        build(&mut frame, 0.2);
        assert_eq!(
            selected.get(),
            Some(last),
            "Enter accepts the last option reached by Up"
        );
    }
}
