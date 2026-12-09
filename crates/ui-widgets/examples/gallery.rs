//! The in-crate gallery for the generic control kit.
//!
//! The shell is deliberately built from the kit's own navigation controls:
//! `NavRail` for the left index, `Breadcrumb` for location and `Tabs` for the
//! sections of the controls page. The browser page uses the host's optional
//! WebView capability alongside the generic controls.
//!
//! Run: `cargo run --release -p ui-widgets --example gallery`

use ui_core::layout::{AxisSize, Grow, SizeClass};
use ui_core::view::{MotionPreference, Provider, ThemePreference};
use ui_core::{
    Component, Cx, Id, Insets, Interactive, Keyed, NodeElement, ParentElement, Signal, Styled,
    View, Weight,
};
use ui_host::{Options, WebViewHostExt, WebViewSurfaceExt, WindowCx, css_file, launch};
use ui_widgets::control::{
    Breadcrumb, BreadcrumbItem, Button, ButtonVariant, CheckState, Checkbox, Combobox, Icon,
    IconSet, ListBox, NavItem, NavRail, Pressable, Scroll, Scrollbar, ScrollbarConf, SegmentItem,
    Segmented, Select, SelectOption, Slider, Switch, TabItem, Tabs, VirtualGrid, VirtualItems,
    VirtualList,
};

#[path = "gallery/advanced_controls.rs"]
mod advanced_controls;
#[path = "gallery/webview_page.rs"]
mod webview_page;

use webview_page::{WEBVIEW, WebViewPage, WebViewProvider};

use advanced_controls::{
    ACTIONS as ADVANCED_ACTIONS, AdvancedPage, DISCLOSURE, EDITING, FEEDBACK, LAYOUT, MENUS,
    SURFACES,
};

const OVERVIEW: Id = Id::str("gallery/overview");
const FOUNDATIONS: Id = Id::str("gallery/foundations");
const CONTROLS: Id = Id::str("gallery/controls");

const ACTIONS: Id = Id::str("gallery/controls/actions");
const SELECTION: Id = Id::str("gallery/controls/selection");
const ICONS: Id = Id::str("gallery/controls/icons");
const SCROLLING: Id = Id::str("gallery/controls/scrolling");
const SYSTEM_THEME: Id = Id::str("gallery/theme/system");
const LIGHT_THEME: Id = Id::str("gallery/theme/light");
const DARK_THEME: Id = Id::str("gallery/theme/dark");
const SIDEBAR_WIDTH: f32 = 220.0;

fn main() {
    let styles = ui_css::StyleEnv::new()
        .sheet(ui_widgets::control::style::sheet())
        .sheet(css_file!("examples/gallery.css"));
    let options = Options::new("UI widgets gallery")
        .size(1120.0, 820.0)
        .min_size(760.0, 720.0)
        .locales(
            "en",
            &[
                ("en", include_str!("gallery/en.ftl")),
                ("zh-CN", include_str!("gallery/zh-CN.ftl")),
            ],
        )
        .stylesheet(styles);
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| Gallery {
        page: window.signal(OVERVIEW),
        section: window.signal(ACTIONS),
        clicks: window.signal(0_u32),
        checked: window.signal(CheckState::Checked),
        switched: window.signal(true),
        volume: window.signal(64.0_f32),
        row: window.signal(0_u32),
        theme: window.signal(ThemePreference::System),
        motion_enabled: window.signal(window.motion() != MotionPreference::Reduced),
        motion: window.signal(window.motion()),
        webviews: WebViewProvider {
            host: window.webviews(),
            surface: window.webview_surface(),
        },
    }) {
        eprintln!("gallery: {error}");
        std::process::exit(1);
    }
}

#[derive(PartialEq, ui_host::Component)]
struct Gallery {
    page: Signal<Id>,
    section: Signal<Id>,
    clicks: Signal<u32>,
    checked: Signal<CheckState>,
    switched: Signal<bool>,
    volume: Signal<f32>,
    row: Signal<u32>,
    theme: Signal<ThemePreference>,
    motion_enabled: Signal<bool>,
    motion: Signal<MotionPreference>,
    webviews: WebViewProvider,
}

impl Gallery {
    fn actions_card(&self) -> View {
        let clicks = self.clicks.clone();
        let shown = self.clicks.clone();
        View::column()
            .class("gallery-card")
            .child(section_title("Actions"))
            .child(
                View::row()
                    .gap(8.0)
                    .child(Button::new("Filled").variant(ButtonVariant::Filled))
                    .child(Button::new("Tonal").variant(ButtonVariant::Tonal))
                    .child(Button::new("Outlined").variant(ButtonVariant::Outlined))
                    .child(Button::new("Ghost").variant(ButtonVariant::Ghost))
                    .child(Button::new("Disabled").disabled(true))
                    .child(
                        Button::new("Increment")
                            .leading(Icon::glyph("add", IconSet::Outlined).size(18.0))
                            .on_click(move || clicks.update(|value| *value += 1)),
                    )
                    .child(View::reactive(move |_cx| {
                        View::text(format!("{} clicks", shown.get())).class("gallery-value")
                    })),
            )
            .into()
    }

    fn selection_card(&self) -> View {
        let checked = self.checked.clone();
        let switched = self.switched.clone();
        let volume = self.volume.clone();
        let shown_checked = self.checked.clone();
        let shown_switched = self.switched.clone();
        let shown_volume = self.volume.clone();
        View::column()
            .class("gallery-card")
            .child(section_title("Selection and value"))
            .child(
                View::row()
                    .gap(24.0)
                    .cross_align(0.0)
                    .cross_pos(0.5)
                    .child(Checkbox::new(checked).child(View::text("Remember the choice")))
                    .child(
                        View::row()
                            .gap(10.0)
                            .cross_align(0.0)
                            .cross_pos(0.5)
                            .child(Switch::new(switched))
                            .child(View::text("Enable the option")),
                    )
                    .child(
                        View::column()
                            .gap(4.0)
                            .width(260.0)
                            .child(View::text("Volume").class("gallery-value"))
                            .child(Slider::new(volume).width(260.0)),
                    )
                    .child(View::reactive(move |_cx| {
                        View::text(format!(
                            "{} / {} / {:.0}",
                            match shown_checked.get() {
                                CheckState::Unchecked => "unchecked",
                                CheckState::Checked => "checked",
                                CheckState::Indeterminate => "mixed",
                            },
                            if shown_switched.get() { "on" } else { "off" },
                            shown_volume.get()
                        ))
                        .class("gallery-value")
                    })),
            )
            .into()
    }

    fn icons_card(&self) -> View {
        View::column()
            .class("gallery-card")
            .child(section_title("Icons"))
            .child(
                View::row()
                    .gap(28.0)
                    .children(["add", "search", "settings", "favorite"].map(|name| {
                        View::column()
                            .class("gallery-icon-cell")
                            .child(Icon::glyph(name, IconSet::Outlined).size(20.0).view())
                            .child(View::text(name).class("gallery-value"))
                    })),
            )
            .into()
    }

    fn scrolling_card(&self, _cx: &mut Cx<'_>) -> View {
        let row = self.row.clone();
        View::from(VirtualCollections { row })
    }

    fn overview_cards(&self, cx: &Cx<'_>) -> Vec<View> {
        vec![
            home_page(
                &cx.tr("gallery-overview-lead"),
                &cx.tr("gallery-overview-copy"),
            )
            .into(),
            View::column()
                .class("gallery-card")
                .child(section_title(&cx.tr("gallery-overview-glance")))
                .child(View::row().gap(12.0).children([
                    stat_card("5", &cx.tr("kit-page-count")),
                    stat_card("10,000", &cx.tr("kit-row-count")),
                    stat_card("0", &cx.tr("gallery-style-pack-count")),
                ]))
                .into(),
        ]
    }

    fn foundations_cards(&self, cx: &Cx<'_>) -> Vec<View> {
        vec![
            View::column()
                .class("gallery-card")
                .child(section_title(&cx.tr("gallery-foundations-colour")))
                .child(View::row().gap(10.0).children([
                    swatch("accent", "Accent"),
                    swatch("surface", "Surface"),
                    swatch("muted", "Muted"),
                    swatch("border", "Border"),
                    swatch("text", "Text"),
                ]))
                .into(),
            View::column()
                .class("gallery-card")
                .child(section_title(&cx.tr("gallery-foundations-type")))
                .child(View::text("Quiet Instrument").class("gallery-type-display"))
                .child(View::text(cx.tr("gallery-foundations-copy")).class("gallery-type-body"))
                .child(View::text("LABEL / 12 PX / MUTED").class("gallery-type-caption"))
                .into(),
        ]
    }

    fn controls_cards(&self, cx: &mut Cx<'_>, section: Id) -> Vec<View> {
        let tabs = View::column()
            .class("gallery-card")
            .child(section_title(&cx.tr("gallery-control-families")))
            .child(Tabs::new(
                self.section.clone(),
                [
                    TabItem::new(ACTIONS, "Actions")
                        .icon(Icon::glyph("add", IconSet::Outlined).size(18.0)),
                    TabItem::new(SELECTION, "Selection")
                        .icon(Icon::glyph("tune", IconSet::Outlined).size(18.0)),
                    TabItem::new(ICONS, "Icons")
                        .icon(Icon::glyph("favorite", IconSet::Outlined).size(18.0)),
                    TabItem::new(SCROLLING, "Scrolling")
                        .icon(Icon::glyph("description", IconSet::Outlined).size(18.0)),
                ],
            ));
        vec![
            tabs.into(),
            match section {
                SELECTION => self.selection_card(),
                ICONS => self.icons_card(),
                SCROLLING => self.scrolling_card(cx),
                _ => self.actions_card(),
            },
        ]
    }

    fn card_page(cx: &Cx<'_>, page: Id, cards: Vec<View>, after: Vec<View>) -> View {
        let grid = Id::of(("gallery/card-grid", page));
        let available = cx
            .constraints_of(grid)
            .map(|value| value.max.w)
            .filter(|width| width.is_finite())
            .unwrap_or_else(|| cx.width() as f32 - SIDEBAR_WIDTH);
        let column_count = gallery_card_column_count(available);
        let mut columns = (0..column_count).map(|_| Vec::new()).collect::<Vec<_>>();
        for (index, card) in cards.into_iter().enumerate() {
            columns[index % column_count].push(card);
        }
        let mut flow = View::row()
            .class("gallery-card-flow")
            .node_id(grid)
            .cross_align(0.0)
            .gap(12.0);
        if column_count == 1 {
            flow = flow.class("narrow");
        }
        for (index, cards) in columns.into_iter().enumerate() {
            let mut column = View::column().class("gallery-card-column").key(Id::of((
                "gallery/card-column",
                page,
                index,
            )));
            for card in cards {
                column = column.child(card);
            }
            flow = flow.child(column);
        }
        let mut body = View::column().class("gallery-page").child(flow);
        for overlay in after {
            body = body.child(overlay);
        }
        body.into()
    }
}

fn collection_reveal_button(
    label: String,
    target: ui_core::ElementRef,
    generation: ui_core::CollectionGeneration,
    key: Id,
) -> Button {
    Button::new(label)
        .focusability(ui_core::Focusability::Sequential)
        .shortcut(
            ui_core::KeyChord::new(ui_core::Key::Space, ui_core::Modifiers::NONE),
            ui_core::ShortcutId("gallery.virtual.reveal"),
        )
        .shortcut(
            ui_core::KeyChord::new(ui_core::Key::Enter, ui_core::Modifiers::NONE),
            ui_core::ShortcutId("gallery.virtual.reveal"),
        )
        .activation_keys(ui_core::input::event::ActivationKeys {
            shortcut: ui_core::ShortcutId("gallery.virtual.reveal"),
            space: true,
            enter: true,
        })
        .on(
            ui_core::EventKind::Click | ui_core::EventKind::Shortcut | ui_core::EventKind::Activate,
            move |event| {
                if matches!(event.event, ui_core::Event::KeyRepeated { .. })
                    || event.shortcut.is_some_and(|shortcut| {
                        shortcut != ui_core::ShortcutId("gallery.virtual.reveal")
                    })
                {
                    return;
                }
                let origin = if event.shortcut.is_some() {
                    ui_core::input::event::ActivationOrigin::Keyboard
                } else {
                    ui_core::input::event::ActivationOrigin::Pointer
                };
                if event.claim_activation(origin).is_none() {
                    return;
                }
                drop(event.scroll_to_key(
                    &target,
                    &generation,
                    key,
                    ui_core::input::scroll::ScrollAlignment::End,
                    ui_core::input::scroll::ScrollBehavior::Instant,
                ));
            },
        )
}

#[derive(PartialEq, ui_host::Component)]
struct VirtualCollections {
    row: Signal<u32>,
}

impl VirtualCollections {
    fn content(&self, cx: &mut Cx<'_>) -> View {
        let row = self.row.clone();
        let shown_row = self.row.clone();
        let items = cx.use_signal(Id::str("gallery/virtual-items"), || {
            VirtualItems::new((0..10_000usize).map(Id::of)).map(std::rc::Rc::new)
        });
        let items = match items.get() {
            Ok(items) => items,
            Err(error) => {
                log::error!("gallery virtual keys rejected: {error}");
                return View::empty();
            }
        };
        let target = cx
            .use_signal(Id::str("gallery/virtual-target"), ui_core::ElementRef::new)
            .get();
        let request_target = target.clone();
        let measured_target = cx
            .use_signal(Id::str("gallery/measured-target"), ui_core::ElementRef::new)
            .get();
        let generation = items.generation();
        let row_label = cx.tr("gallery-virtual-row");
        let list = VirtualList::new(items.clone(), 40.0, move |index, _, rectangle| {
            let selected = row.clone();
            Pressable::new()
                .class("gallery-row")
                .height(40.0)
                .width(rectangle.width)
                .on_click(move || selected.set(index as u32))
                .child(View::text(format!("{row_label} {index}")))
                .into()
        })
        .and_then(|list| list.gap(4.0));
        let list = match list {
            Ok(list) => list.overscan(160.0),
            Err(error) => {
                log::error!("gallery virtual list rejected: {error}");
                return View::empty();
            }
        };
        let cell_label = cx.tr("gallery-virtual-cell");
        let grid = VirtualGrid::new(items.clone(), 4, 44.0, 8.0, move |index, _, rectangle| {
            Pressable::new()
                .class("gallery-row")
                .width(rectangle.width)
                .height(44.0)
                .child(View::text(format!("{cell_label} {index}")))
                .into()
        })
        .and_then(|grid| grid.gap(8.0));
        let grid = match grid {
            Ok(grid) => grid.overscan(150.0),
            Err(error) => {
                log::error!("gallery virtual grid rejected: {error}");
                return View::empty();
            }
        };
        let heights = cx.use_signal(Id::str("gallery/variable-axis"), || {
            ui_core::layout::virtual_axis::IndexedAxis::new(
                (0..10_000).map(|index| 28.0 + (index % 5) as f32 * 8.0),
                4.0,
                4.0,
                4.0,
            )
        });
        let heights = match heights.get() {
            Ok(heights) => heights,
            Err(error) => {
                log::error!("gallery indexed axis rejected: {error}");
                return View::empty();
            }
        };
        let indexed_label = cx.tr("gallery-virtual-row");
        let indexed = VirtualList::indexed(items.clone(), heights, move |index, _, rectangle| {
            Pressable::new()
                .class("gallery-row")
                .width(rectangle.width)
                .height(rectangle.height.unwrap_or_default())
                .child(View::text(format!("{indexed_label} {index}")))
                .into()
        });
        let indexed = match indexed {
            Ok(list) => list.overscan(150.0),
            Err(error) => {
                log::error!("gallery indexed list rejected: {error}");
                return View::empty();
            }
        };
        let estimates = match ui_core::layout::virtual_axis::IndexedAxis::estimated(
            10_000, 40.0, 4.0, 4.0, 4.0,
        ) {
            Ok(axis) => axis,
            Err(error) => {
                log::error!("gallery measured axis rejected: {error}");
                return View::empty();
            }
        };
        let measured_label = cx.tr("gallery-virtual-row");
        let measured = match VirtualList::measured(items, estimates, move |index, _, rectangle| {
            Pressable::new()
                .class("gallery-row")
                .width(rectangle.width)
                .child(View::text(format!(
                    "{measured_label} {index} {}",
                    measured_label.repeat(1 + index % 9)
                )))
                .into()
        }) {
            Ok(list) => list.overscan(150.0),
            Err(error) => {
                log::error!("gallery measured list rejected: {error}");
                return View::empty();
            }
        };
        let selected_label = cx.tr("gallery-virtual-selected");
        View::column()
            .class("gallery-card")
            .child(
                View::row()
                    .cross_align(0.0)
                    .cross_pos(0.5)
                    .gap(8.0)
                    .child(section_title(&cx.tr("gallery-virtual-title")))
                    .child(View::reactive(move |_cx| {
                        View::text(format!("{selected_label} {}", shown_row.get()))
                            .class("gallery-value")
                    })),
            )
            .child(collection_reveal_button(
                cx.tr("gallery-virtual-reveal"),
                request_target,
                generation.clone(),
                Id::of(9_999usize),
            ))
            .child(
                View::stack()
                    .relative()
                    .size(SizeClass {
                        width: AxisSize::fill(0.0, 0.0),
                        height: AxisSize::fixed(190.0),
                        grow_x: Grow::No,
                        grow_y: Grow::No,
                    })
                    .child(
                        list.bind(&target)
                            .key("gallery-virtual-list")
                            .class("gallery-scroll")
                            .node_id(Id::str("gallery-scroll"))
                            .size(SizeClass {
                                width: AxisSize::fill(0.0, 0.0),
                                height: AxisSize::fixed(190.0),
                                grow_x: Grow::No,
                                grow_y: Grow::No,
                            }),
                    )
                    .child(
                        Scrollbar::vertical(Id::str("gallery-scroll"))
                            .conf(ScrollbarConf::always().thumb_min(24.0)),
                    ),
            )
            .child(View::text(cx.tr("gallery-virtual-grid")))
            .child(
                grid.height(190.0)
                    .class("gallery-scroll")
                    .key("gallery-virtual-grid"),
            )
            .child(View::text(cx.tr("gallery-virtual-indexed")))
            .child(
                indexed
                    .height(190.0)
                    .class("gallery-scroll")
                    .key("gallery-indexed-list"),
            )
            .child(VirtualOptions {})
            .child(VirtualMenu {})
            .child(VirtualMutations {})
            .child(View::text(cx.tr("gallery-virtual-measured")))
            .child(collection_reveal_button(
                cx.tr("gallery-virtual-reveal"),
                measured_target.clone(),
                generation,
                Id::of(9_999usize),
            ))
            .child(
                measured
                    .bind(&measured_target)
                    .key("gallery-virtual-measured")
                    .height(190.0)
                    .class("gallery-scroll"),
            )
            .into()
    }
}

#[derive(PartialEq, ui_host::Component)]
struct VirtualMutations {}

impl Component for VirtualMutations {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let source = cx.use_signal(Id::str("gallery/virtual-revisions"), || {
            let values = std::rc::Rc::new((0..1_000usize).collect::<Vec<_>>());
            VirtualItems::new(values.iter().copied().map(Id::of))
                .map(|items| (std::rc::Rc::new(items), values))
        });
        let selected = cx.use_signal(
            Id::str("gallery/virtual-revision-selected"),
            || None::<usize>,
        );
        let (items, values) = match source.get() {
            Ok(source) => source,
            Err(error) => {
                log::error!("gallery revised source rejected: {error}");
                return View::empty();
            }
        };
        let mut actions = View::row().gap(8.0);
        for (action, label) in [
            (0, "gallery-virtual-insert"),
            (1, "gallery-virtual-remove"),
            (2, "gallery-virtual-reverse"),
        ] {
            let source = source.clone();
            let selected = selected.clone();
            actions = actions.child(Button::new(cx.tr(label)).on_click(move || {
                let Ok((items, previous)) = source.get() else {
                    return;
                };
                let mut values = previous.as_ref().clone();
                match action {
                    0 => values.insert(
                        0,
                        values.iter().copied().max().unwrap_or(0).saturating_add(1),
                    ),
                    1 => values.retain(|value| Some(*value) != selected.get()),
                    _ => values.reverse(),
                }
                match items.revised(values.iter().copied().map(Id::of)) {
                    Ok(items) => {
                        source.set(Ok((std::rc::Rc::new(items), std::rc::Rc::new(values))))
                    }
                    Err(error) => log::error!("gallery collection revision rejected: {error}"),
                }
            }));
        }
        let label = cx.tr("gallery-virtual-row");
        let list = match VirtualList::new(items, 40.0, move |index, _, constraints| {
            let Some(value) = values.get(index).copied() else {
                return View::empty();
            };
            View::from(VirtualEditableRow {
                value,
                label: label.clone(),
                selected: selected.clone(),
                width: constraints.width,
            })
        }) {
            Ok(list) => list,
            Err(error) => {
                log::error!("gallery revised list rejected: {error}");
                return View::empty();
            }
        };
        View::column()
            .gap(8.0)
            .child(section_title(&cx.tr("gallery-virtual-revisions")))
            .child(View::text(cx.tr("gallery-virtual-revisions-help")))
            .child(actions)
            .child(list.height(190.0).class("gallery-scroll"))
            .into()
    }
}

#[derive(PartialEq, ui_host::Component)]
struct VirtualEditableRow {
    width: f32,
    value: usize,
    label: String,
    selected: Signal<Option<usize>>,
}

impl Component for VirtualEditableRow {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let initial = format!("{} {}", self.label, self.value);
        let editor = cx.use_signal(Id::str("gallery/virtual-row-editor"), || {
            ui_core::input::edit::TextEditor::new(&initial)
        });
        let selected = self.selected.clone();
        let value = self.value;
        View::row()
            .class("gallery-virtual-edit-row")
            .width(self.width)
            .height(40.0)
            .cross_pos(0.5)
            .gap(8.0)
            .child(Button::new(initial.clone()).on_click(move || selected.set(Some(value))))
            .child(
                ui_widgets::control::TextField::new(editor)
                    .accessible_name(initial)
                    .width(180.0)
                    .height(32.0),
            )
    }
}

#[derive(PartialEq, ui_host::Component)]
struct VirtualMenu {}

impl Component for VirtualMenu {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        use ui_widgets::control::{Menu, MenuButton, MenuEntryFocus};
        let opened = cx.use_signal(Id::str("gallery/virtual-menu-open"), || {
            None::<MenuEntryFocus>
        });
        let anchor = cx
            .use_signal(
                Id::str("gallery/virtual-menu-anchor"),
                ui_core::ElementRef::new,
            )
            .get();
        let target = cx
            .use_signal(
                Id::str("gallery/virtual-menu-target"),
                ui_core::ElementRef::new,
            )
            .get();
        let retained = cx.use_signal(Id::str("gallery/virtual-menu-items"), || {
            None::<(String, std::rc::Rc<Vec<ui_core::menu::MenuItem>>)>
        });
        let label = cx.tr("gallery-virtual-row");
        let items = match retained.get().filter(|(previous, _)| previous == &label) {
            Some((_, items)) => items,
            None => {
                let items = std::rc::Rc::new(
                    (0..10_000usize)
                        .map(|index| {
                            ui_core::menu::MenuItem::new(Id::of(index), format!("{label} {index}"))
                        })
                        .collect::<Vec<_>>(),
                );
                retained.set(Some((label, items.clone())));
                items
            }
        };
        let entry = opened.get();
        let request = opened.clone();
        let mut body = View::column().gap(8.0).child(
            MenuButton::new(
                cx.tr("gallery-virtual-menu"),
                entry.is_some(),
                move |entry| request.set(entry),
            )
            .bind(&anchor)
            .controls(&target),
        );
        if let Some(entry) = entry {
            let selected = opened.clone();
            let dismissed = opened.clone();
            body = body.child(
                Menu::from_shared(&anchor, items)
                    .bind(&target)
                    .entry_focus(entry)
                    .virtualize_fixed_rows(28.0, 2.0, 4.0)
                    .max_menu_height(280.0)
                    .on_select(move |_| selected.set(None))
                    .on_close(move |_| dismissed.set(None)),
            );
        }
        body
    }
}

#[derive(PartialEq, ui_host::Component)]
struct VirtualOptions {}

impl Component for VirtualOptions {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = cx.use_signal(Id::str("gallery/virtual-option-value"), || None::<Id>);
        let editor = cx.use_signal(Id::str("gallery/virtual-option-editor"), || {
            ui_core::input::edit::TextEditor::new("")
        });
        let retained = cx.use_signal(Id::str("gallery/virtual-option-controls"), || {
            None::<(String, ListBox, Select, Combobox)>
        });
        let label = cx.tr("gallery-virtual-row");
        let (list, select, combo) = match retained.get().filter(|(previous, ..)| previous == &label)
        {
            Some((_, list, select, combo)) => (list, select, combo),
            None => {
                let options = || {
                    (0..10_000usize).map(|index| {
                        SelectOption::new(Id::of(index), format!("{label} {index}"))
                            .disabled(index == 2)
                    })
                };
                let list = ListBox::bound(label.clone(), selected.clone(), options())
                    .virtualize_fixed_rows(32.0, 2.0, 4.0)
                    .height(190.0);
                let select = Select::bound(label.clone(), selected.clone(), options())
                    .placeholder(label.clone())
                    .virtualize_fixed_rows(32.0, 2.0, 4.0);
                let combo = Combobox::bound(label.clone(), editor, selected.clone(), options())
                    .placeholder(label.clone())
                    .virtualize_fixed_rows(32.0, 2.0, 4.0);
                retained.set(Some((label, list.clone(), select.clone(), combo.clone())));
                (list, select, combo)
            }
        };
        View::column()
            .gap(8.0)
            .child(section_title(&cx.tr("gallery-virtual-options")))
            .child(View::text(cx.tr("gallery-virtual-options-help")))
            .child(select)
            .child(combo)
            .child(list)
    }
}

impl Component for VirtualCollections {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        self.content(cx)
    }
}

impl Component for Gallery {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let page = self.page.get();
        let section = self.section.get();
        let navigation = self.page.clone();
        let breadcrumb_navigation = self.page.clone();
        let title = advanced_controls::page_title(cx, page).unwrap_or_else(|| page_title(cx, page));
        let group = page_group(cx, page);
        let group_destination = page_group_destination(page);
        let body = match page {
            WEBVIEW => View::from(WebViewPage {
                provider: self.webviews.clone(),
            })
            .key(page),
            FOUNDATIONS => Self::card_page(cx, page, self.foundations_cards(cx), Vec::new()),
            CONTROLS => {
                let cards = self.controls_cards(cx, section);
                Self::card_page(cx, page, cards, Vec::new())
            }
            EDITING | MENUS | SURFACES | FEEDBACK | DISCLOSURE | LAYOUT | ADVANCED_ACTIONS => {
                View::from(AdvancedPage { page }).key(page)
            }
            _ => Self::card_page(cx, page, self.overview_cards(cx), Vec::new()),
        };
        let selected_theme = match self.theme.get() {
            ThemePreference::System => SYSTEM_THEME,
            ThemePreference::Light => LIGHT_THEME,
            ThemePreference::Dark => DARK_THEME,
        };
        let theme = self.theme.clone();
        let motion = if self.motion_enabled.get() {
            MotionPreference::Full
        } else {
            MotionPreference::Reduced
        };
        if self.motion.peek() != motion {
            self.motion.set(motion);
        }

        let content = View::row()
            .class("gallery")
            .class(ui_widgets::control::style::ROOT_CLASS)
            .fill()
            .child(
                View::column()
                    .class("gallery-sidebar")
                    .size(SizeClass {
                        width: AxisSize::fixed(SIDEBAR_WIDTH),
                        height: AxisSize::fill(0.0, 0.0),
                        grow_x: Grow::No,
                        grow_y: Grow::No,
                    })
                    .child(
                        View::row()
                            .class("gallery-sidebar-header")
                            .height(44.0)
                            .cross_align(0.0)
                            .cross_pos(0.5)
                            .gap(8.0)
                            .child(
                                Icon::glyph("dashboard", IconSet::Outlined)
                                    .size(17.0)
                                    .view(),
                            )
                            .child(
                                View::text(cx.tr("gallery-app-name"))
                                    .class("gallery-brand")
                                    .font_size(14.0)
                                    .font_weight(Weight::BOLD),
                            ),
                    )
                    .child(
                        Scroll::vertical()
                            .class("gallery-sidebar-scroll")
                            .size(SizeClass {
                                width: AxisSize::fill(0.0, 0.0),
                                height: AxisSize::fill(0.0, 0.0),
                                grow_x: Grow::No,
                                grow_y: Grow::Split(1.0),
                            })
                            .child(
                                View::column()
                                    .class("gallery-sidebar-nav-content")
                                    .padding(Insets::new(8.0, 8.0, 12.0, 8.0))
                                    .child(
                                        NavRail::new(
                                            navigation,
                                            [
                                                NavItem::header(
                                                    Id::str("gallery/group/start"),
                                                    cx.tr("gallery-group-start"),
                                                ),
                                                NavItem::new(
                                                    OVERVIEW,
                                                    cx.tr("gallery-nav-overview"),
                                                )
                                                .icon(
                                                    Icon::glyph("dashboard", IconSet::Outlined)
                                                        .size(18.0),
                                                ),
                                                NavItem::header(
                                                    Id::str("gallery/group/foundations"),
                                                    cx.tr("gallery-group-foundations"),
                                                ),
                                                NavItem::new(
                                                    FOUNDATIONS,
                                                    cx.tr("gallery-nav-foundations"),
                                                )
                                                .icon(
                                                    Icon::glyph("palette", IconSet::Outlined)
                                                        .size(18.0),
                                                ),
                                                NavItem::header(
                                                    Id::str("gallery/group/components"),
                                                    cx.tr("gallery-group-components"),
                                                ),
                                                NavItem::new(
                                                    CONTROLS,
                                                    cx.tr("gallery-nav-controls"),
                                                )
                                                .icon(
                                                    Icon::glyph("widgets", IconSet::Outlined)
                                                        .size(18.0),
                                                ),
                                                NavItem::header(
                                                    Id::str("gallery/group/families"),
                                                    cx.tr("gallery-group-families"),
                                                ),
                                                NavItem::new(
                                                    WEBVIEW,
                                                    cx.tr("gallery-webview-title"),
                                                )
                                                .icon(
                                                    Icon::glyph("language", IconSet::Outlined)
                                                        .size(18.0),
                                                ),
                                                NavItem::new(
                                                    ADVANCED_ACTIONS,
                                                    cx.tr("kit-actions-title"),
                                                )
                                                .icon(
                                                    Icon::glyph("touch_app", IconSet::Outlined)
                                                        .size(18.0),
                                                ),
                                                NavItem::new(EDITING, cx.tr("kit-editing-title"))
                                                    .icon(
                                                        Icon::glyph("edit", IconSet::Outlined)
                                                            .size(18.0),
                                                    ),
                                                NavItem::new(MENUS, cx.tr("kit-menus-title")).icon(
                                                    Icon::glyph("menu", IconSet::Outlined)
                                                        .size(18.0),
                                                ),
                                                NavItem::new(SURFACES, cx.tr("kit-surfaces-title"))
                                                    .icon(
                                                        Icon::glyph("layers", IconSet::Outlined)
                                                            .size(18.0),
                                                    ),
                                                NavItem::new(FEEDBACK, cx.tr("kit-feedback-title"))
                                                    .icon(
                                                        Icon::glyph(
                                                            "hourglass_empty",
                                                            IconSet::Outlined,
                                                        )
                                                        .size(18.0),
                                                    ),
                                                NavItem::new(LAYOUT, cx.tr("kit-layout-title"))
                                                    .icon(
                                                        Icon::glyph(
                                                            "view_column",
                                                            IconSet::Outlined,
                                                        )
                                                        .size(18.0),
                                                    ),
                                                NavItem::new(
                                                    DISCLOSURE,
                                                    cx.tr("kit-disclosure-title"),
                                                )
                                                .icon(
                                                    Icon::glyph("expand_more", IconSet::Outlined)
                                                        .size(18.0),
                                                ),
                                            ],
                                        )
                                        .class("gallery-nav"),
                                    ),
                            ),
                    )
                    .child(
                        View::column()
                            .class("gallery-sidebar-footer")
                            .child(
                                View::row()
                                    .class("gallery-preference-row")
                                    .child(View::text(cx.tr("gallery-motion")))
                                    .child(
                                        Switch::new(self.motion_enabled.clone())
                                            .accessible_name(cx.tr("gallery-motion")),
                                    ),
                            )
                            .child(View::text(cx.tr("gallery-theme")).class("gallery-value"))
                            .child(
                                Segmented::controlled(
                                    cx.tr("gallery-theme"),
                                    Some(selected_theme),
                                    [
                                        SegmentItem::new(
                                            SYSTEM_THEME,
                                            cx.tr("gallery-theme-system"),
                                        )
                                        .icon_only(
                                            Icon::glyph("desktop_windows", IconSet::Outlined)
                                                .size(18.0),
                                        ),
                                        SegmentItem::new(LIGHT_THEME, cx.tr("gallery-theme-light"))
                                            .icon_only(
                                                Icon::glyph("light_mode", IconSet::Outlined)
                                                    .size(18.0),
                                            ),
                                        SegmentItem::new(DARK_THEME, cx.tr("gallery-theme-dark"))
                                            .icon_only(
                                                Icon::glyph("dark_mode", IconSet::Outlined)
                                                    .size(18.0),
                                            ),
                                    ],
                                    move |request| {
                                        let preference = match request.proposed {
                                            Some(SYSTEM_THEME) => ThemePreference::System,
                                            Some(LIGHT_THEME) => ThemePreference::Light,
                                            Some(DARK_THEME) => ThemePreference::Dark,
                                            _ => return,
                                        };
                                        theme.set(preference);
                                    },
                                )
                                .class("gallery-theme-selector"),
                            )
                            .child(
                                View::text(cx.tr(match selected_theme {
                                    LIGHT_THEME => "gallery-theme-light",
                                    DARK_THEME => "gallery-theme-dark",
                                    _ => "gallery-theme-system",
                                }))
                                .class("gallery-value"),
                            ),
                    ),
            )
            .child(
                View::column()
                    .class("gallery-content")
                    .size(SizeClass {
                        width: AxisSize::fill(0.0, 0.0),
                        height: AxisSize::fill(0.0, 0.0),
                        grow_x: Grow::Split(1.0),
                        grow_y: Grow::No,
                    })
                    .child(
                        View::row()
                            .class("gallery-content-header")
                            .height(44.0)
                            .cross_align(0.0)
                            .cross_pos(0.5)
                            .padding(Insets::new(0.0, 12.0, 0.0, 12.0))
                            .child(
                                Breadcrumb::new([
                                    BreadcrumbItem::new(group_destination, group),
                                    BreadcrumbItem::new(page, title),
                                ])
                                .on_navigate(move |id| breadcrumb_navigation.set(id)),
                            ),
                    )
                    .child(
                        Scroll::vertical()
                            .class("gallery-content-scroll")
                            .size(SizeClass {
                                width: AxisSize::fill(0.0, 0.0),
                                height: AxisSize::fill(0.0, 0.0),
                                grow_x: Grow::No,
                                grow_y: Grow::Split(1.0),
                            })
                            .child(body),
                    ),
            );
        View::provide(
            Provider::theme(self.theme.clone()),
            View::provide(Provider::motion(self.motion.clone()), content),
        )
    }
}

fn gallery_card_column_count(width: f32) -> usize {
    const MIN_CARD_WIDTH: f32 = 320.0;
    const PAGE_GUTTERS: f32 = 32.0;
    const COLUMN_GAP: f32 = 12.0;

    if width < MIN_CARD_WIDTH * 2.0 + PAGE_GUTTERS + COLUMN_GAP {
        1
    } else {
        2
    }
}

fn page_title(cx: &Cx<'_>, page: Id) -> String {
    cx.tr(match page {
        FOUNDATIONS => "gallery-nav-foundations",
        CONTROLS => "gallery-nav-controls",
        WEBVIEW => "gallery-webview-title",
        _ => "gallery-nav-overview",
    })
}

fn page_group(cx: &Cx<'_>, page: Id) -> String {
    cx.tr(match page {
        FOUNDATIONS => "gallery-group-foundations",
        OVERVIEW => "gallery-group-start",
        CONTROLS => "gallery-group-components",
        _ => "gallery-group-families",
    })
}

fn page_group_destination(page: Id) -> Id {
    match page {
        FOUNDATIONS => FOUNDATIONS,
        OVERVIEW => OVERVIEW,
        CONTROLS => CONTROLS,
        _ => ADVANCED_ACTIONS,
    }
}

fn home_page(title: &str, blurb: &str) -> ui_core::Div {
    View::column().gap(16.0).child(
        View::column()
            .class("gallery-card")
            .gap(8.0)
            .child(
                View::text(title)
                    .class("gallery-lead")
                    .font_size(16.0)
                    .font_weight(Weight::BOLD),
            )
            .child(View::text(blurb).class("gallery-subtitle")),
    )
}

fn stat_card(value: &str, label: &str) -> View {
    View::column()
        .class("gallery-stat")
        .grow()
        .gap(2.0)
        .child(
            View::text(value)
                .font_size(22.0)
                .font_weight(Weight::BOLD)
                .class("gallery-stat-value"),
        )
        .child(View::text(label).class("gallery-value"))
        .into()
}

fn swatch(class: &'static str, label: &str) -> View {
    View::column()
        .class("gallery-swatch-cell")
        .gap(6.0)
        .child(ui_core::div().class("gallery-swatch").class(class))
        .child(View::text(label).class("gallery-value"))
        .into()
}

fn section_title(label: &str) -> View {
    View::text(label)
        .class("gallery-section-title")
        .font_size(13.0)
        .font_weight(Weight::BOLD)
        .into()
}
