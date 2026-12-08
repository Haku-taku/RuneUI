//! Additional generic control surface beyond the small controls page.

use ui_core::input::edit::TextEditor;
use ui_core::input::handlers::EventKind;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::layout::Presentation;
use ui_core::view::{FocusScope, InitialFocus, Popup, PopupAnchor, PopupDismissReason};
use ui_core::{
    Component, Cx, ElementRef, Family, Focusability, Id, Interactive, Key, Keyed, MenuIcon,
    MenuItem, Modifiers, NodeElement, ParentElement, Signal, Slotted, Styled, TextInput,
    TranslationArg, View,
};
use ui_widgets::control::{
    Accordion, AccordionItem, Badge, Button, ButtonVariant, Callout, Card, Collapsible, Combobox,
    Dialog, EmptyState, Field, Icon, IconButton, IconSet, Link, ListBox, Menu, MenuButton,
    MenuEntryFocus, MenuSelection, NavRailEntry, ProgressBar, RadioGroup, RadioItem, Scroll,
    SegmentItem, Segmented, Select, SelectOption, Slider, SplitView, StatusTone, TextArea,
    TextField, ToggleButton, Tooltip,
};

pub(super) const ACTIONS: Id = Id::str("gallery/advanced/actions");
pub(super) const EDITING: Id = Id::str("gallery/advanced/editing");
pub(super) const MENUS: Id = Id::str("gallery/advanced/menus");
pub(super) const SURFACES: Id = Id::str("gallery/advanced/surfaces");
pub(super) const FEEDBACK: Id = Id::str("gallery/advanced/feedback");
pub(super) const LAYOUT: Id = Id::str("gallery/advanced/layout");
pub(super) const DISCLOSURE: Id = Id::str("gallery/advanced/disclosure");

pub(super) fn page_title(cx: &Cx<'_>, page: Id) -> Option<String> {
    Some(cx.tr(match page {
        ACTIONS => "kit-actions-title",
        EDITING => "kit-editing-title",
        MENUS => "kit-menus-title",
        SURFACES => "kit-surfaces-title",
        FEEDBACK => "kit-feedback-title",
        DISCLOSURE => "kit-disclosure-title",
        LAYOUT => "kit-layout-title",
        _ => return None,
    }))
}

pub(super) struct GalleryPage {
    pub(super) cards: Vec<View>,
    pub(super) after: Vec<View>,
}

impl GalleryPage {
    fn new(cards: Vec<View>) -> Self {
        Self {
            cards,
            after: Vec::new(),
        }
    }
}

#[derive(PartialEq, ui_host::Component)]
pub(super) struct AdvancedPage {
    pub(super) page: Id,
}

impl Component for AdvancedPage {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let content = gallery_page(cx, self.page);
        super::Gallery::card_page(cx, self.page, content.cards, content.after)
    }
}

fn gallery_page(cx: &mut Cx<'_>, page: Id) -> GalleryPage {
    match page {
        EDITING => editing(cx),
        MENUS => menus(cx),
        SURFACES => surfaces(cx),
        FEEDBACK => feedback(cx),
        DISCLOSURE => disclosures(cx),
        LAYOUT => layouts(cx),
        _ => {
            let mut page = actions(cx);
            page.cards.push(radio_groups(cx));
            page.cards.push(value_selection(cx));
            page.cards.push(segmented(cx));
            page
        }
    }
}

fn segmented(cx: &mut Cx<'_>) -> View {
    const FIRST: Id = Id::str("segment/first");
    const SECOND: Id = Id::str("segment/second");
    const THIRD: Id = Id::str("segment/third");
    let selected = cx.use_signal(Id::str("segment/value"), || Some(FIRST));
    let read_only = cx.use_signal(Id::str("segment/read-only"), || false);
    let disabled = cx.use_signal(Id::str("segment/disabled"), || false);
    let reject = cx.use_signal(Id::str("segment/reject"), || false);
    let rejected = reject.get();
    let accepted = selected.clone();
    card(cx, "kit-segmented-title", "kit-segmented-help")
        .child(ToggleButton::bound(
            cx.tr("kit-read-only"),
            read_only.clone(),
        ))
        .child(ToggleButton::bound(cx.tr("kit-disabled"), disabled.clone()))
        .child(ToggleButton::bound(cx.tr("kit-radio-reject"), reject))
        .child(
            Segmented::controlled(
                cx.tr("kit-segmented-title"),
                selected.get(),
                [
                    SegmentItem::new(FIRST, cx.tr("kit-segment-list")),
                    SegmentItem::new(SECOND, cx.tr("kit-segment-grid")).disabled(true),
                    SegmentItem::new(THIRD, cx.tr("kit-segment-details")),
                ],
                move |request| {
                    if !rejected {
                        accepted.set(request.proposed);
                    }
                },
            )
            .read_only(read_only.get())
            .disabled(disabled.get()),
        )
        .child(
            View::text(cx.tr(match selected.get() {
                Some(FIRST) => "kit-segment-list",
                Some(THIRD) => "kit-segment-details",
                _ => "kit-radio-none",
            }))
            .class("gallery-value"),
        )
        .into()
}

fn disclosures(cx: &mut Cx<'_>) -> GalleryPage {
    const FIRST: Id = Id::str("disclosure/first");
    const SECOND: Id = Id::str("disclosure/second");
    const THIRD: Id = Id::str("disclosure/third");
    let single = cx.use_signal(Id::str("disclosure/single"), || Some(FIRST));
    let multiple = cx.use_signal(Id::str("disclosure/multiple"), || vec![FIRST]);
    let opened = cx.use_signal(Id::str("disclosure/open"), || false);
    let read_only = cx.use_signal(Id::str("disclosure/read-only"), || false);
    let disabled = cx.use_signal(Id::str("disclosure/disabled"), || false);
    let reject = cx.use_signal(Id::str("disclosure/reject"), || false);
    let editor = cx.use_signal(Id::str("disclosure/editor"), || TextEditor::new(""));
    let multiple_editor = cx.use_signal(Id::str("disclosure/multiple-editor"), || {
        TextEditor::new("")
    });
    let items = |editor: Signal<TextEditor>| {
        vec![
            AccordionItem::new(FIRST, cx.tr("kit-disclosure-first"))
                .child(View::text(cx.tr("kit-disclosure-body")))
                .child(TextField::new(editor).accessible_name(cx.tr("kit-disclosure-input"))),
            AccordionItem::new(SECOND, cx.tr("kit-disclosure-second"))
                .disabled(true)
                .child(View::text(cx.tr("kit-disclosure-body"))),
            AccordionItem::new(THIRD, cx.tr("kit-disclosure-third"))
                .child(View::text(cx.tr("kit-disclosure-body")))
                .child(Button::new(cx.tr("kit-disclosure-close")).on_click({
                    let single = single.clone();
                    let multiple = multiple.clone();
                    move || {
                        single.set(None);
                        multiple.set(Vec::new());
                    }
                })),
        ]
    };
    let rejected = reject.get();
    let accepted = single.clone();
    GalleryPage::new(vec![
        card(cx, "kit-disclosure-title", "kit-disclosure-help")
            .child(ToggleButton::bound(
                cx.tr("kit-read-only"),
                read_only.clone(),
            ))
            .child(ToggleButton::bound(cx.tr("kit-disabled"), disabled.clone()))
            .child(ToggleButton::bound(cx.tr("kit-radio-reject"), reject))
            .child(
                Accordion::single_controlled(
                    cx.tr("kit-accordion-single"),
                    single.get(),
                    items(editor),
                    move |request| {
                        if !rejected {
                            accepted.set(request.proposed);
                        }
                    },
                )
                .read_only(read_only.get())
                .disabled(disabled.get()),
            )
            .into(),
        card(cx, "kit-accordion-multiple", "kit-accordion-multiple-help")
            .child(
                Accordion::multiple(
                    cx.tr("kit-accordion-multiple"),
                    multiple.clone(),
                    items(multiple_editor),
                )
                .read_only(read_only.get())
                .disabled(disabled.get()),
            )
            .into(),
        card(cx, "kit-collapsible-title", "kit-collapsible-help")
            .child(
                Collapsible::bound(cx.tr("kit-collapsible-trigger"), opened)
                    .read_only(read_only.get())
                    .disabled(disabled.get())
                    .child(View::text(cx.tr("kit-disclosure-body"))),
            )
            .into(),
    ])
}

fn value_selection(cx: &mut Cx<'_>) -> View {
    let selected = cx.use_signal(Id::str("selection/value"), || None::<Id>);
    let read_only = cx.use_signal(Id::str("selection/read-only"), || false);
    let disabled = cx.use_signal(Id::str("selection/disabled"), || false);
    let follows = cx.use_signal(Id::str("selection/follows"), || false);
    let options: Vec<_> = (1..=30)
        .map(|index| {
            SelectOption::new(
                Id::of(("selection", index)),
                cx.tr_with(
                    "kit-option",
                    &[("number", TranslationArg::Number(index.into()))],
                ),
            )
            .disabled(index == 2)
        })
        .collect();
    let is_read_only = read_only.get();
    let is_disabled = disabled.get();
    let follows_focus = follows.get();
    let field_value = selected.clone();
    let field_options = options.clone();
    let placeholder = cx.tr("kit-select-placeholder");
    let clear = selected.clone();
    let label = options
        .iter()
        .find(|option| Some(option.id()) == selected.get())
        .map_or_else(
            || cx.tr("kit-radio-none"),
            |option| option.label().to_string(),
        );
    card(cx, "kit-selection-title", "kit-selection-help")
        .child(ToggleButton::bound(cx.tr("kit-read-only"), read_only))
        .child(ToggleButton::bound(cx.tr("kit-disabled"), disabled))
        .child(ToggleButton::bound(cx.tr("kit-selection-follows"), follows))
        .child(Field::new(cx.tr("kit-select-name"), move |control| {
            control.apply(
                Select::bound("", field_value.clone(), field_options.clone())
                    .placeholder(placeholder.clone())
                    .read_only(is_read_only)
                    .disabled(is_disabled),
            )
        }))
        .child(
            Scroll::vertical().height(220.0).child(
                ListBox::bound(cx.tr("kit-select-name"), selected, options)
                    .read_only(is_read_only)
                    .disabled(is_disabled)
                    .selection_follows_focus(follows_focus),
            ),
        )
        .child(Button::new(cx.tr("kit-radio-clear")).on_click(move || clear.set(None)))
        .child(View::text(label).class("gallery-value"))
        .into()
}

fn card(cx: &Cx<'_>, title: &str, description: &str) -> ui_core::Div {
    View::column()
        .class("gallery-card")
        .child(super::section_title(&cx.tr(title)))
        .child(View::text(cx.tr(description)).class("gallery-subtitle"))
}

fn radio_groups(cx: &mut Cx<'_>) -> View {
    const FIRST: Id = Id::str("gallery/radio/first");
    const SECOND: Id = Id::str("gallery/radio/second");
    const THIRD: Id = Id::str("gallery/radio/third");
    let selected = cx.use_signal(Id::str("radio/value"), || None::<Id>);
    let read_only = cx.use_signal(Id::str("radio/read-only"), || false);
    let disabled = cx.use_signal(Id::str("radio/disabled"), || false);
    let reject = cx.use_signal(Id::str("radio/reject"), || false);
    let reorder = cx.use_signal(Id::str("radio/reorder"), || false);
    let requests = cx.use_signal(Id::str("radio/requests"), || 0_u32);
    let mut items = vec![
        RadioItem::new(FIRST, cx.tr("kit-radio-first")),
        RadioItem::new(SECOND, cx.tr("kit-radio-second")).disabled(true),
        RadioItem::new(THIRD, cx.tr("kit-radio-third")),
    ];
    if reorder.get() {
        items.reverse();
    }
    let before = selected.get();
    let is_read_only = read_only.get();
    let is_disabled = disabled.get();
    let rejected = reject.get();
    let accepted = selected.clone();
    let counter = requests.clone();
    let clear = selected.clone();
    let label = cx.tr(match before {
        Some(FIRST) => "kit-radio-first",
        Some(THIRD) => "kit-radio-third",
        _ => "kit-radio-none",
    });
    card(cx, "kit-radio-title", "kit-radio-help")
        .child(ToggleButton::bound(cx.tr("kit-read-only"), read_only))
        .child(ToggleButton::bound(cx.tr("kit-disabled"), disabled))
        .child(ToggleButton::bound(cx.tr("kit-radio-reject"), reject))
        .child(ToggleButton::bound(cx.tr("kit-radio-reorder"), reorder))
        .child(View::text(cx.tr("kit-radio-group")))
        .child(
            RadioGroup::controlled(cx.tr("kit-radio-group"), before, items, {
                let accepted = accepted.clone();
                let counter = counter.clone();
                move |request| {
                    counter.update(|value| *value += 1);
                    if !rejected {
                        accepted.set(request.proposed);
                    }
                }
            })
            .read_only(is_read_only)
            .disabled(is_disabled),
        )
        .child(Button::new(cx.tr("kit-radio-clear")).on_click(move || clear.set(None)))
        .child(
            View::text(cx.tr_with(
                "kit-radio-value",
                &[
                    ("value", TranslationArg::Str(&label)),
                    ("count", TranslationArg::Number(requests.get().into())),
                ],
            ))
            .class("gallery-value"),
        )
        .into()
}

fn actions(cx: &mut Cx<'_>) -> GalleryPage {
    let count = cx.use_signal(Id::str("actions/count"), || 0_u32);
    let selected = cx.use_signal(Id::str("actions/selected"), || false);
    let destination = cx.use_signal(Id::str("actions/destination"), || false);
    let increment = count.clone();
    let icon_increment = count.clone();
    let link_destination = destination.clone();
    let entry_destination = destination.clone();
    let shown = count.get();
    let current = destination.get();
    GalleryPage::new(vec![
        card(cx, "kit-actions-title", "kit-actions-help")
            .child(
                View::row()
                    .class("gallery-actions")
                    .child(
                        Button::new(cx.tr("kit-open"))
                            .variant(ButtonVariant::Filled)
                            .on_click(move || increment.update(|value| *value += 1)),
                    )
                    .child(
                        IconButton::new(cx.tr("kit-refresh"))
                            .icon(Icon::glyph("refresh", IconSet::Outlined).size(18.0).view())
                            .on_click(move || icon_increment.update(|value| *value += 1)),
                    )
                    .child(
                        IconButton::new(cx.tr("kit-remove"))
                            .icon(Icon::glyph("delete", IconSet::Outlined).size(18.0).view())
                            .disabled(true),
                    ),
            )
            .child(ToggleButton::bound(cx.tr("kit-details"), selected))
            .child(
                ToggleButton::controlled(cx.tr("kit-fixed-option"), true, |_| {}).read_only(true),
            )
            .child(
                View::text(cx.tr_with(
                    "kit-action-count",
                    &[("count", TranslationArg::Number(shown.into()))],
                ))
                .class("gallery-value"),
            )
            .child(Link::new(cx.tr("kit-home")).on_click(move || link_destination.set(false)))
            .child(
                NavRailEntry::new(cx.tr("kit-components"))
                    .selected(current)
                    .slot(
                        NavRailEntry::LEADING,
                        Icon::glyph("folder", IconSet::Outlined).size(18.0).view(),
                    )
                    .on_click(move || entry_destination.set(true)),
            )
            .child(NavRailEntry::new(cx.tr("kit-unavailable-destination")).disabled(true))
            .child(
                View::text(cx.tr(if current {
                    "kit-location-components"
                } else {
                    "kit-location-home"
                }))
                .class("gallery-value"),
            )
            .into(),
    ])
}

fn editing(cx: &mut Cx<'_>) -> GalleryPage {
    let editor = cx.use_signal(Id::str("editing/text"), || TextEditor::new(""));
    let multiline = cx.use_signal(Id::str("editing/multiline"), || TextEditor::new(""));
    let read_only = cx.use_signal(Id::str("editing/read-only"), || false);
    let disabled = cx.use_signal(Id::str("editing/disabled"), || false);
    let validate = cx.use_signal(Id::str("editing/validate"), || false);
    let single = editor.clone();
    let multiple = multiline.clone();
    let is_read_only = read_only.get();
    let is_disabled = disabled.get();
    let invalid = validate.get() && editor.with(|model| model.value().text.trim().is_empty());
    let placeholder = cx.tr("kit-name-placeholder");
    let selection = editor.with(|model| model.value().selection);
    GalleryPage::new(vec![
        card(cx, "kit-field-title", "kit-field-help")
            .child(
                View::column()
                    .gap(8.0)
                    .child(ToggleButton::bound(cx.tr("kit-read-only"), read_only))
                    .child(ToggleButton::bound(cx.tr("kit-disabled"), disabled))
                    .child(ToggleButton::bound(cx.tr("kit-validate"), validate)),
            )
            .child(
                Field::new(cx.tr("kit-name"), move |control| {
                    control.apply(
                        TextField::new(single.clone())
                            .placeholder(placeholder.clone())
                            .read_only(is_read_only)
                            .disabled(is_disabled),
                    )
                })
                .required(true)
                .invalid(invalid)
                .error(cx.tr("kit-name-error"))
                .description(cx.tr("kit-name-hint")),
            )
            .child(
                View::text(cx.tr_with(
                    "kit-selection",
                    &[
                        (
                            "anchor",
                            TranslationArg::Number(selection.anchor.offset as f64),
                        ),
                        (
                            "caret",
                            TranslationArg::Number(selection.caret.offset as f64),
                        ),
                    ],
                ))
                .class("gallery-value"),
            )
            .into(),
        card(cx, "kit-area-title", "kit-area-help")
            .child(Field::new(cx.tr("kit-notes"), move |control| {
                control.apply(
                    TextArea::new(multiple.clone())
                        .read_only(is_read_only)
                        .disabled(is_disabled)
                        .height(160.0),
                )
            }))
            .into(),
        View::from(InlineEditing {}).key("inline-editing"),
        View::from(CompletionExample {}).key("completion"),
    ])
}

#[derive(PartialEq, ui_host::Component)]
struct CompletionExample {}

impl Component for CompletionExample {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let editor = cx.use_signal(Id::str("completion/editor"), || TextEditor::new(""));
        let selected = cx.use_signal(Id::str("completion/selected"), || None::<Id>);
        let read_only = cx.use_signal(Id::str("completion/read-only"), || false);
        let disabled = cx.use_signal(Id::str("completion/disabled"), || false);
        let reject = cx.use_signal(Id::str("completion/reject"), || false);
        let query = editor.with(|model| model.value().text.to_lowercase());
        let options: Vec<_> = (1..=30)
            .map(|index| {
                SelectOption::new(
                    Id::of(("completion", index)),
                    cx.tr_with(
                        "kit-option",
                        &[("number", TranslationArg::Number(index.into()))],
                    ),
                )
                .disabled(index == 2)
            })
            .collect();
        let current = options
            .iter()
            .find(|option| Some(option.id()) == selected.get())
            .map_or_else(
                || cx.tr("kit-radio-none"),
                |option| option.label().to_owned(),
            );
        let filtered: Vec<_> = options
            .iter()
            .filter(|option| option.label().to_lowercase().contains(&query))
            .cloned()
            .collect();
        let empty = filtered.is_empty();
        let rejected = reject.get();
        let is_read_only = read_only.get();
        let is_disabled = disabled.get();
        let before = selected.get();
        let accepted = selected.clone();
        let query_editor = editor.clone();
        let placeholder = cx.tr("kit-combobox-placeholder");
        card(cx, "kit-combobox-title", "kit-combobox-help")
            .child(ToggleButton::bound(cx.tr("kit-read-only"), read_only))
            .child(ToggleButton::bound(cx.tr("kit-disabled"), disabled))
            .child(ToggleButton::bound(cx.tr("kit-radio-reject"), reject))
            .child(Field::new(cx.tr("kit-select-name"), move |control| {
                let accepted = accepted.clone();
                let query_editor = query_editor.clone();
                let options = options.clone();
                control.apply(
                    Combobox::controlled(
                        "",
                        editor.clone(),
                        before,
                        filtered.clone(),
                        move |request| {
                            if !rejected {
                                accepted.set(request.proposed);
                                if let Some(option) = options
                                    .iter()
                                    .find(|option| Some(option.id()) == request.proposed)
                                {
                                    query_editor.update(|model| {
                                        model.set_text(option.label());
                                    });
                                }
                            }
                        },
                    )
                    .placeholder(placeholder.clone())
                    .read_only(is_read_only)
                    .disabled(is_disabled),
                )
            }))
            .child_if(empty, || View::text(cx.tr("kit-no-results")))
            .child(View::text(current).class("gallery-value"))
    }
}

#[derive(PartialEq, ui_host::Component)]
struct InlineEditing {}

impl Component for InlineEditing {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let initial = cx.tr("kit-inline-initial");
        let editor = cx.use_signal(Id::str("inline/editor"), || TextEditor::new(initial));
        let editing = cx.use_signal(Id::str("inline/open"), || false);
        let input = cx
            .use_signal(Id::str("inline/input"), ElementRef::new)
            .get();
        let open = editing.get();
        let change = editing.clone();
        let close = editing.clone();
        let text = editor.with(|model| model.value().text.clone());
        let body: View = if open {
            FocusScope::new()
                .initial_focus(InitialFocus::Target(input.clone()))
                .child(
                    View::column()
                        .gap(8.0)
                        .child(
                            TextInput::new()
                                .editor(editor)
                                .bind(&input)
                                .accessible_name(cx.tr("kit-inline-name"))
                                .class("gallery-inline-text"),
                        )
                        .child(Button::new(cx.tr("kit-done")).on_click(move || close.set(false))),
                )
                .into()
        } else {
            View::column()
                .gap(8.0)
                .child(View::text(text).class("gallery-inline-text"))
                .child(Button::new(cx.tr("kit-edit")).on_click(move || change.set(true)))
                .into()
        };
        card(cx, "kit-inline-title", "kit-inline-help").child(body)
    }
}

const MENU_DETAILS: Id = Id::str("sample/menu/details");
const MENU_NAME: Id = Id::str("sample/menu/name");
const MENU_DATE: Id = Id::str("sample/menu/date");
const MENU_OPEN: Id = Id::str("sample/menu/open");

#[derive(PartialEq, ui_host::Component)]
struct MenuExample {
    platform: bool,
    context_menu: bool,
}

impl Component for MenuExample {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let opened = cx.use_signal(Id::str("menu/open"), || None::<MenuEntryFocus>);
        let details = cx.use_signal(Id::str("menu/details"), || false);
        let sorting = cx.use_signal(Id::str("menu/sort"), || MENU_NAME);
        let status = cx.use_signal(Id::str("menu/status"), || "kit-menu-ready".to_string());
        let count = cx.use_signal(Id::str("menu/count"), || 0_u32);
        let point = cx.use_signal(Id::str("menu/point"), || None::<ui_core::Point>);
        let anchor = cx.use_signal(Id::str("menu/anchor"), ElementRef::new).get();
        let menu = cx
            .use_signal(Id::str("menu/surface"), ElementRef::new)
            .get();
        let entry = opened.get();
        let change = opened.clone();
        let trigger: View = if self.context_menu {
            let pointer_point = point.clone();
            let keyboard_point = point.clone();
            let keyboard_open = opened.clone();
            View::column()
                .class("gallery-context-target")
                .bind(&anchor)
                .focusability(Focusability::Sequential)
                .accessible_name(cx.tr("kit-context-target"))
                .has_popup(ui_core::view::Role::MENU)
                .expanded(entry.is_some())
                .controls(&menu)
                .shortcut(
                    KeyChord::new(Key::Menu, Modifiers::NONE),
                    ShortcutId("gallery.context-menu"),
                )
                .shortcut(
                    KeyChord::new(
                        Key::Function(10),
                        Modifiers {
                            shift: true,
                            ..Modifiers::NONE
                        },
                    ),
                    ShortcutId("gallery.context-menu"),
                )
                .on(EventKind::SecondaryClick, move |event| {
                    pointer_point.set(event.pointer);
                    change.set(Some(MenuEntryFocus::First));
                    event.stop();
                })
                .on(EventKind::Shortcut, move |event| {
                    if event.shortcut == Some(ShortcutId("gallery.context-menu")) {
                        keyboard_point.set(None);
                        keyboard_open.set(Some(MenuEntryFocus::First));
                        event.stop();
                    }
                })
                .child(View::text(cx.tr("kit-context-target")))
                .into()
        } else {
            MenuButton::new(cx.tr("kit-menu-trigger"), entry.is_some(), move |entry| {
                change.set(entry)
            })
            .bind(&anchor)
            .controls(&menu)
            .into()
        };
        let mut body = View::column()
            .gap(12.0)
            .child(trigger)
            .child(MenuButton::new(cx.tr("kit-menu-disabled"), false, |_| {}).disabled(true))
            .child(View::text(cx.tr(&status.get())).class("gallery-value"))
            .child(
                View::text(cx.tr_with(
                    "kit-action-count",
                    &[("count", TranslationArg::Number(count.get().into()))],
                ))
                .class("gallery-value"),
            );
        if let Some(entry) = entry {
            let items = menu_items(cx, details.get(), sorting.get());
            let close = opened.clone();
            let dismissed = status.clone();
            let placement = point
                .get()
                .map_or_else(|| PopupAnchor::Element(anchor.clone()), PopupAnchor::Point);
            body = body.child(
                Menu::new(placement, items)
                    .bind(&menu)
                    .entry_focus(entry)
                    .prefer_presentation(if self.platform {
                        Presentation::Platform
                    } else {
                        Presentation::Parent
                    })
                    .max_menu_height(280.0)
                    .on_select(move |selection| {
                        accept_menu(selection, &details, &sorting, &status);
                        count.update(|value| *value += 1);
                        opened.set(None);
                    })
                    .on_close(move |reason| {
                        close.set(None);
                        dismissed.set(dismiss_status(reason).into());
                    }),
            );
        }
        body
    }
}

fn menu_items(cx: &Cx<'_>, details: bool, sorting: Id) -> Vec<MenuItem> {
    let icon = |glyph| MenuIcon::new(Family::Named(IconSet::Outlined.family()), glyph);
    let group = Id::str("sample/menu/sort");
    vec![
        MenuItem::new(MENU_OPEN, cx.tr("kit-open")).with_chord(
            KeyChord::new(
                Key::Char('o'),
                Modifiers {
                    ctrl: true,
                    ..Modifiers::NONE
                },
            ),
            cx.tr("kit-open-shortcut"),
        ),
        MenuItem::new(Id::str("sample/menu/copy"), cx.tr("kit-copy")).compact(icon('\u{e14d}')),
        MenuItem::new(Id::str("sample/menu/paste"), cx.tr("kit-paste")).compact(icon('\u{e14f}')),
        MenuItem::separator(),
        MenuItem::new(MENU_DETAILS, cx.tr("kit-details")).checkable(details),
        MenuItem::submenu(
            Id::str("sample/menu/sort-submenu"),
            cx.tr("kit-sort"),
            vec![
                MenuItem::new(MENU_NAME, cx.tr("kit-sort-name")).radio(group, sorting == MENU_NAME),
                MenuItem::new(MENU_DATE, cx.tr("kit-sort-date")).radio(group, sorting == MENU_DATE),
                MenuItem::submenu(
                    Id::str("sample/menu/more"),
                    cx.tr("kit-more"),
                    vec![
                        MenuItem::new(Id::str("sample/menu/ascending"), cx.tr("kit-ascending")),
                        MenuItem::new(Id::str("sample/menu/descending"), cx.tr("kit-descending")),
                    ],
                ),
            ],
        ),
        MenuItem::new(Id::str("sample/menu/delete"), cx.tr("kit-remove"))
            .disabled_because(cx.tr("kit-no-selection")),
        MenuItem::submenu(
            Id::str("sample/menu/recent"),
            cx.tr("kit-recent"),
            (1..=40)
                .map(|index| {
                    MenuItem::new(
                        Id::of(("sample/recent", index)),
                        cx.tr_with(
                            "kit-recent-item",
                            &[("number", TranslationArg::Number(index.into()))],
                        ),
                    )
                })
                .collect(),
        ),
    ]
}

fn accept_menu(
    selection: MenuSelection,
    details: &Signal<bool>,
    sorting: &Signal<Id>,
    status: &Signal<String>,
) {
    match selection.id {
        MENU_DETAILS => {
            if let Some(checked) = selection.checked {
                details.set(checked);
            }
        }
        MENU_NAME | MENU_DATE => sorting.set(selection.id),
        _ => {}
    }
    status.set(
        match selection.id {
            MENU_DETAILS => "kit-menu-details-changed",
            MENU_NAME => "kit-menu-sort-name",
            MENU_DATE => "kit-menu-sort-date",
            MENU_OPEN => "kit-menu-opened",
            _ => "kit-menu-selected",
        }
        .into(),
    );
}

fn dismiss_status(reason: PopupDismissReason) -> &'static str {
    match reason {
        PopupDismissReason::Escape => "kit-closed-escape",
        PopupDismissReason::Tab => "kit-closed-tab",
        PopupDismissReason::OutsidePress => "kit-closed-outside",
        PopupDismissReason::AnchorUnavailable => "kit-closed-anchor",
    }
}

fn menus(cx: &mut Cx<'_>) -> GalleryPage {
    let platform = cx.use_signal(Id::str("menus/platform"), || false);
    let presentation = platform.get();
    GalleryPage::new(vec![
        card(cx, "kit-menus-title", "kit-menu-help")
            .child(ToggleButton::bound(cx.tr("kit-platform"), platform))
            .child(
                View::from(MenuExample {
                    platform: presentation,
                    context_menu: false,
                })
                .key("standalone-menu"),
            )
            .child(
                View::from(MenuExample {
                    platform: presentation,
                    context_menu: true,
                })
                .key("context-menu"),
            )
            .into(),
    ])
}

fn surfaces(cx: &mut Cx<'_>) -> GalleryPage {
    let opened = cx.use_signal(Id::str("surfaces/dialog"), || false);
    let popup_opened = cx.use_signal(Id::str("surfaces/popup"), || false);
    let platform = cx.use_signal(Id::str("surfaces/platform"), || false);
    let editor = cx.use_signal(Id::str("surfaces/editor"), || TextEditor::new(""));
    let counter = cx.use_signal(Id::str("surfaces/counter"), || 0_u32);
    let status = cx.use_signal(Id::str("surfaces/status"), || {
        "kit-dialog-ready".to_string()
    });
    let anchor = cx
        .use_signal(Id::str("surfaces/anchor"), ElementRef::new)
        .get();
    let initial = cx
        .use_signal(Id::str("surfaces/initial"), ElementRef::new)
        .get();
    let presentation = if platform.get() {
        Presentation::Platform
    } else {
        Presentation::Parent
    };
    let open_dialog = opened.clone();
    let open_popup = popup_opened.clone();
    let cards = vec![
        View::from(
            card(cx, "kit-surfaces-title", "kit-dialog-help")
                .child(ToggleButton::bound(cx.tr("kit-platform"), platform))
                .child(
                    Button::new(cx.tr("kit-open-dialog")).on_click(move || open_dialog.set(true)),
                )
                .child(
                    Button::new(cx.tr("kit-open-popup"))
                        .bind(&anchor)
                        .on_click(move || open_popup.set(true)),
                )
                .child(View::text(cx.tr(&status.get())).class("gallery-value")),
        ),
        View::from(card(cx, "kit-tooltip-title", "kit-tooltip-help").child(TooltipExample {})),
    ];
    let mut after = Vec::new();
    if opened.get() {
        let cancel = opened.clone();
        let saved = opened.clone();
        let report = status.clone();
        let save_report = status.clone();
        let field_editor = editor.clone();
        let increment = counter.clone();
        let shown = counter.get();
        after.push(
            Dialog::new(cx.tr("kit-dialog-title"))
                .prefer_presentation(if presentation == Presentation::Platform {
                    Presentation::Window
                } else {
                    Presentation::Parent
                })
                .initial_focus(InitialFocus::Target(initial.clone()))
                .on_close(move |reason| {
                    opened.set(false);
                    report.set(dismiss_status(reason).into());
                })
                .child(
                    View::column()
                        .class("gallery-dialog-content")
                        .child(
                            Field::new(cx.tr("kit-name"), move |control| {
                                control.apply(TextField::new(field_editor.clone()))
                            })
                            .control_ref(&initial),
                        )
                        .child(
                            View::from(MenuExample {
                                platform: presentation == Presentation::Platform,
                                context_menu: false,
                            })
                            .key("dialog-menu"),
                        )
                        .child(
                            IconButton::new(cx.tr("kit-refresh"))
                                .icon(Icon::glyph("refresh", IconSet::Outlined).size(18.0).view())
                                .on_click(move || increment.update(|value| *value += 1)),
                        )
                        .child(View::text(cx.tr_with(
                            "kit-action-count",
                            &[("count", TranslationArg::Number(shown.into()))],
                        ))),
                )
                .slot(
                    Dialog::ACTIONS,
                    View::row()
                        .gap(8.0)
                        .child(Button::new(cx.tr("kit-cancel")).on_click(move || cancel.set(false)))
                        .child(
                            Button::new(cx.tr("kit-save"))
                                .variant(ButtonVariant::Filled)
                                .on_click(move || {
                                    saved.set(false);
                                    save_report.set("kit-dialog-saved".into());
                                }),
                        ),
                )
                .into(),
        );
    }
    if popup_opened.get() {
        let close = popup_opened.clone();
        let report = status.clone();
        let increment = counter.clone();
        after.push(
            Popup::new(&anchor)
                .class("gallery-card")
                .class("gallery-popup")
                .constrain_to_bounds(true)
                .prefer_presentation(presentation)
                .initial_focus(InitialFocus::First)
                .on_dismiss(ui_core::view::Callback::new(move |reason| {
                    popup_opened.set(false);
                    report.set(dismiss_status(reason).into());
                }))
                .child(
                    Scroll::vertical().child(
                        View::column()
                            .class("gallery-dialog-content")
                            .child(TextField::new(editor).accessible_name(cx.tr("kit-name")))
                            .child(
                                View::from(MenuExample {
                                    platform: presentation == Presentation::Platform,
                                    context_menu: false,
                                })
                                .key("popup-menu"),
                            )
                            .child(
                                Button::new(cx.tr("kit-refresh"))
                                    .on_click(move || increment.update(|value| *value += 1)),
                            )
                            .child(View::text(cx.tr_with(
                                "kit-action-count",
                                &[("count", TranslationArg::Number(counter.get().into()))],
                            )))
                            .child(
                                Button::new(cx.tr("kit-done")).on_click(move || close.set(false)),
                            ),
                    ),
                )
                .into(),
        );
    }
    GalleryPage { cards, after }
}

#[derive(PartialEq, ui_host::Component)]
struct TooltipExample {}

impl Component for TooltipExample {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let anchor = cx
            .use_signal(Id::str("tooltip/anchor"), ElementRef::new)
            .get();
        let description = cx
            .use_signal(Id::str("tooltip/description"), ElementRef::new)
            .get();
        let suppressed = cx.use_signal(Id::str("tooltip/suppressed"), || false);
        let eligible = cx.hovered_in_component() || cx.focused_in_component();
        if !eligible && suppressed.get() {
            suppressed.set(false);
        }
        let reveal = suppressed.clone();
        let mut body = View::row().child(
            IconButton::new(cx.tr("kit-info"))
                .bind(&anchor)
                .described_by([description.clone()])
                .on_click(move || reveal.set(false))
                .icon(Icon::glyph("info", IconSet::Outlined).size(18.0).view()),
        );
        if eligible && !suppressed.get() {
            body = body.child(
                Tooltip::new(&anchor)
                    .bind(&description)
                    .on_close(move |_| suppressed.set(true))
                    .child(View::text(cx.tr("kit-tooltip-text"))),
            );
        }
        body
    }
}

fn feedback(cx: &mut Cx<'_>) -> GalleryPage {
    let progress = cx.use_signal(Id::str("feedback/progress"), || 35.0_f32);
    let attempts = cx.use_signal(Id::str("feedback/attempts"), || 0_u32);
    let shown = progress.get();
    let retry = attempts.clone();
    let reset = progress.clone();
    GalleryPage::new(vec![
        status_surfaces(cx),
        View::from(
            card(cx, "kit-progress-title", "kit-progress-help")
                .child(ProgressBar::new(
                    cx.tr("kit-progress-name"),
                    f64::from(shown) / 100.0,
                ))
                .child(Slider::new(progress))
                .child(Button::new(cx.tr("kit-reset")).on_click(move || reset.set(0.0)))
                .child(View::text(cx.tr_with(
                    "kit-progress-value",
                    &[("percent", TranslationArg::Number(shown.into()))],
                ))),
        ),
        View::from(
            card(cx, "kit-empty-title", "kit-empty-help")
                .child(
                    EmptyState::new(cx.tr("kit-no-results"))
                        .description(cx.tr("kit-no-results-help"))
                        .slot(
                            EmptyState::ICON,
                            Icon::glyph("search", IconSet::Outlined).size(28.0).view(),
                        )
                        .slot(
                            EmptyState::ACTIONS,
                            Button::new(cx.tr("kit-retry"))
                                .on_click(move || retry.update(|value| *value += 1)),
                        ),
                )
                .child(View::text(cx.tr_with(
                    "kit-retry-count",
                    &[("count", TranslationArg::Number(attempts.get().into()))],
                ))),
        ),
    ])
}

fn status_surfaces(cx: &mut Cx<'_>) -> View {
    let attempts = cx.use_signal(Id::str("status-surfaces/attempts"), || 0_u32);
    let retry = attempts.clone();
    card(cx, "kit-status-surfaces-title", "kit-status-surfaces-help")
        .child(
            Card::new()
                .slot(Card::HEADER, super::section_title(&cx.tr("kit-card-title")))
                .child(View::text(cx.tr("kit-card-body")))
                .slot(
                    Card::FOOTER,
                    Badge::new(cx.tr("kit-badge-information")).tone(StatusTone::Information),
                ),
        )
        .child(
            View::column()
                .gap(8.0)
                .child(Badge::new(cx.tr("kit-badge-neutral")))
                .child(Badge::new(cx.tr("kit-badge-success")).tone(StatusTone::Success))
                .child(Badge::new(cx.tr("kit-badge-warning")).tone(StatusTone::Warning))
                .child(Badge::new(cx.tr("kit-badge-danger")).tone(StatusTone::Danger)),
        )
        .child(
            Callout::new(cx.tr("kit-callout-info"))
                .slot(
                    Callout::ICON,
                    Icon::glyph("info", IconSet::Outlined).size(20.0).view(),
                )
                .child(View::text(cx.tr("kit-callout-body"))),
        )
        .child(
            Callout::new(cx.tr("kit-callout-success"))
                .tone(StatusTone::Success)
                .child(View::text(cx.tr("kit-callout-static"))),
        )
        .child(
            Callout::new(cx.tr("kit-callout-warning"))
                .tone(StatusTone::Warning)
                .child(View::text(cx.tr("kit-callout-static"))),
        )
        .child(
            Callout::new(cx.tr("kit-callout-danger"))
                .tone(StatusTone::Danger)
                .child(View::text(cx.tr("kit-callout-action-help")))
                .slot(
                    Callout::ACTIONS,
                    Button::new(cx.tr("kit-retry"))
                        .on_click(move || retry.update(|value| *value += 1)),
                ),
        )
        .child(View::text(cx.tr_with(
            "kit-retry-count",
            &[("count", TranslationArg::Number(attempts.get().into()))],
        )))
        .into()
}

fn layouts(cx: &mut Cx<'_>) -> GalleryPage {
    let disabled = cx.use_signal(Id::str("split/disabled"), || false);
    let read_only = cx.use_signal(Id::str("split/read-only"), || false);
    GalleryPage::new(vec![
        HorizontalSplitExample {
            disabled: disabled.clone(),
            read_only: read_only.clone(),
        }
        .into(),
        VerticalSplitExample {
            disabled,
            read_only,
        }
        .into(),
    ])
}

#[derive(PartialEq, ui_host::Component)]
struct HorizontalSplitExample {
    disabled: Signal<bool>,
    read_only: Signal<bool>,
}

impl Component for HorizontalSplitExample {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let horizontal = cx.use_signal(Id::str("split/horizontal"), || 0.4_f32);
        let reject = cx.use_signal(Id::str("split/reject"), || false);
        let editor = cx.use_signal(Id::str("split/editor"), || TextEditor::new(""));
        let disabled = self.disabled.clone();
        let read_only = self.read_only.clone();
        let accepted = horizontal.clone();
        let rejected = reject.get();
        let reset_horizontal = horizontal.clone();
        card(cx, "kit-split-title", "kit-split-help")
            .child(ToggleButton::bound(cx.tr("kit-disabled"), disabled.clone()))
            .child(ToggleButton::bound(
                cx.tr("kit-read-only"),
                read_only.clone(),
            ))
            .child(ToggleButton::bound(cx.tr("kit-radio-reject"), reject))
            .child(
                SplitView::controlled(
                    cx.tr("kit-split-primary"),
                    horizontal.get(),
                    move |request| {
                        if !rejected {
                            accepted.set(request.proposed);
                        }
                    },
                )
                .range(0.15, 0.85)
                .disabled(disabled.get())
                .read_only(read_only.get())
                .class("gallery-split-horizontal")
                .child(
                    Scroll::vertical().child(
                        View::column()
                            .class("gallery-split-content")
                            .child(View::text(cx.tr("kit-split-primary")))
                            .child(TextField::new(editor).accessible_name(cx.tr("kit-name")))
                            .child(View::text(cx.tr("kit-split-content"))),
                    ),
                )
                .slot(
                    SplitView::SECONDARY,
                    Scroll::vertical().child(
                        View::column()
                            .class("gallery-split-content")
                            .child(View::text(cx.tr("kit-split-secondary")))
                            .child(View::text(cx.tr("kit-split-content")))
                            .child(
                                Button::new(cx.tr("kit-reset"))
                                    .on_click(move || reset_horizontal.set(0.4)),
                            ),
                    ),
                ),
            )
            .child(View::text(cx.tr_with(
                "kit-split-value",
                &[(
                    "percent",
                    TranslationArg::Number(f64::from(horizontal.get() * 100.0)),
                )],
            )))
    }
}

#[derive(PartialEq, ui_host::Component)]
struct VerticalSplitExample {
    disabled: Signal<bool>,
    read_only: Signal<bool>,
}

impl Component for VerticalSplitExample {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let vertical = cx.use_signal(Id::str("split/vertical"), || 0.5_f32);
        let disabled = self.disabled.clone();
        let read_only = self.read_only.clone();
        let reset_vertical = vertical.clone();
        card(cx, "kit-split-vertical", "kit-split-vertical-help").child(
            SplitView::bound(cx.tr("kit-split-primary"), vertical)
                .vertical()
                .range(0.2, 0.8)
                .disabled(disabled.get())
                .read_only(read_only.get())
                .class("gallery-split-vertical")
                .child(
                    Scroll::vertical().child(
                        View::column()
                            .class("gallery-split-content")
                            .child(View::text(cx.tr("kit-split-primary")))
                            .child(View::text(cx.tr("kit-split-content"))),
                    ),
                )
                .slot(
                    SplitView::SECONDARY,
                    Scroll::vertical().child(
                        View::column()
                            .class("gallery-split-content")
                            .child(View::text(cx.tr("kit-split-secondary")))
                            .child(
                                Button::new(cx.tr("kit-reset"))
                                    .on_click(move || reset_vertical.set(0.5)),
                            ),
                    ),
                ),
        )
    }
}
