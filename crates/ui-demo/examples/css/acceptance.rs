use ui_core::input::scroll::{
    EdgeEffect, PanButtons, ScrollBehavior, ScrollConfig, ScrollOutcome, ScrollToOptions,
    WheelSmoothing,
};
use ui_core::tree::element::span;
use ui_core::{ElementRef, EventKind, Key, KeyChord, Modifiers, ShortcutId};
use ui_host::{
    Component, ComponentInputs, Cx, Div, FocusScope, Focusability, Id, Identity, InitialFocus,
    Interactive, Keyed, NodeElement, ParentElement, RestoreFocus, Role, RootAttributes, Slotted,
    Styled, Text, TextInput, TransitionClasses, View,
};

pub const SECTIONS: [&str; 5] = [
    "css-tab-basics",
    "css-tab-composition",
    "css-tab-scroll",
    "css-tab-animation",
    "css-tab-input",
];

pub fn action(label: String, name: &'static str, callback: impl Fn() + 'static) -> Div {
    action_node(label, name).on(EventKind::Click | EventKind::Shortcut, move |event| {
        event.stop();
        callback();
    })
}

fn action_node(label: String, name: &'static str) -> Div {
    Div::new()
        .key(name)
        .class("demo-action")
        .role(Role::BUTTON)
        .focusability(Focusability::Sequential)
        .shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), ShortcutId(name))
        .shortcut(KeyChord::new(Key::Space, Modifiers::NONE), ShortcutId(name))
        .child(Text::new(label))
}

#[derive(PartialEq, ui_host::Component)]
struct ProjectionCard {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
}

impl Component for ProjectionCard {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let clicks = cx.use_signal(Id::str("projection-count"), || 0usize);
        let increment = clicks.clone();
        let header = cx.slot("header").unwrap_or_default();
        let body = cx.children();
        let count = clicks.get() as i64;
        Div::new()
            .column()
            .class("projection-card")
            .child(Text::new("").class("card-title").child(header))
            .child(body)
            .child(action(
                cx.tr_with("css-projection-count", ui_host::args![count]),
                "projection-count",
                move || increment.update(|count| *count += 1),
            ))
    }
}

pub fn composition(cx: &mut Cx<'_>) -> Div {
    let open = cx.use_signal(Id::str("focus-open"), || false);
    let contained = cx.use_signal(Id::str("focus-contained"), || true);
    let extra = cx.use_signal(Id::str("focus-extra"), || false);
    let nested = cx.use_signal(Id::str("focus-nested"), || false);
    let heading = cx
        .use_signal(Id::str("focus-heading"), ElementRef::new)
        .get();
    let show = open.clone();
    let mode = contained.clone();
    let close = open.clone();
    let toggle = extra.clone();
    let open_nested = nested.clone();
    let close_nested = nested.clone();
    let reset_nested = nested.clone();
    let projected = cx.use_signal(Id::str("projection-extra"), || false);
    let add = projected.clone();
    let projection_signal = projected.clone();
    Div::new()
        .column()
        .class("acceptance-stack")
        .child(
            super::card(cx, "css-focus-title", "css-focus-body")
                .child(
                    Div::new()
                        .row()
                        .class("demo-controls")
                        .child(action(cx.tr("css-focus-open"), "focus-open", move || {
                            show.set(true)
                        }))
                        .child(action(
                            cx.tr(if contained.get() {
                                "css-focus-contained"
                            } else {
                                "css-focus-loop"
                            }),
                            "focus-mode",
                            move || mode.update(|value| *value = !*value),
                        )),
                )
                .child(
                    Div::new()
                        .column()
                        .class("focus-stage")
                        .child_if(open.get(), || {
                            FocusScope::new()
                                .key("focus-scope")
                                .loop_focus(true)
                                .contain_focus(contained.get())
                                .initial_focus(&heading)
                                .restore_focus(RestoreFocus::Previous)
                                .child(
                                    Text::new(cx.tr("css-focus-heading"))
                                        .class("focus-heading")
                                        .bind(&heading)
                                        .focusability(Focusability::Programmatic),
                                )
                                .child(
                                    TextInput::new()
                                        .key("focus-editor")
                                        .class("text-input")
                                        .placeholder(cx.tr("css-focus-placeholder")),
                                )
                                .child(action(cx.tr("css-focus-extra"), "focus-extra", move || {
                                    toggle.update(|value| *value = !*value)
                                }))
                                .child_if(extra.get(), || {
                                    action(cx.tr("css-focus-added"), "focus-added", || {})
                                })
                                .child(action(
                                    cx.tr("css-focus-nested-open"),
                                    "focus-nested-open",
                                    move || open_nested.set(true),
                                ))
                                .child_if(nested.get(), || {
                                    FocusScope::new()
                                        .key("nested-scope")
                                        .loop_focus(true)
                                        .contain_focus(true)
                                        .initial_focus(InitialFocus::First)
                                        .restore_focus(RestoreFocus::Previous)
                                        .child(
                                            TextInput::new()
                                                .key("nested-editor")
                                                .class("text-input")
                                                .placeholder(cx.tr("css-focus-nested-placeholder")),
                                        )
                                        .child(action(
                                            cx.tr("css-focus-nested-close"),
                                            "focus-nested-close",
                                            move || close_nested.set(false),
                                        ))
                                })
                                .child(action(cx.tr("css-focus-close"), "focus-close", move || {
                                    reset_nested.set(false);
                                    close.set(false)
                                }))
                        }),
                ),
        )
        .child(
            super::card(cx, "css-projection-title", "css-projection-body")
                .child(action(
                    cx.tr("css-projection-toggle"),
                    "projection-toggle",
                    move || add.update(|value| *value = !*value),
                ))
                .child(
                    ProjectionCard {
                        root: RootAttributes::new(),
                        identity: Identity::new(),
                        inputs: ComponentInputs::new(),
                    }
                    .key("projection-receiver")
                    .class("projection-accent")
                    .slot("header", span(cx.tr("css-projection-header")))
                    .slot("header", span(cx.tr("css-projection-suffix")))
                    .child(
                        TextInput::new()
                            .key("projected-editor")
                            .class("text-input")
                            .placeholder(cx.tr("css-projection-placeholder")),
                    )
                    .child(View::reactive(move |cx| {
                        Div::new()
                            .column()
                            .class("projection-output")
                            .child_if(projection_signal.get(), || {
                                Text::new(cx.tr("css-projection-added"))
                            })
                    })),
                ),
        )
        .child(
            super::card(cx, "css-empty-focus-title", "css-empty-focus-body").child(
                FocusScope::new()
                    .key("empty-scope")
                    .loop_focus(true)
                    .initial_focus(InitialFocus::First),
            ),
        )
}

pub fn scrolling(cx: &mut Cx<'_>) -> Div {
    let smooth = cx.use_signal(Id::str("scroll-smooth"), || true);
    let elastic = cx.use_signal(Id::str("scroll-elastic"), || true);
    let target = cx
        .use_signal(Id::str("scroll-target"), ElementRef::new)
        .get();
    let status = cx.use_signal(Id::str("scroll-status"), || "css-scroll-idle");
    let toggle_smooth = smooth.clone();
    let toggle_elastic = elastic.clone();
    let config = ScrollConfig {
        wheel_smoothing: Some(if smooth.get() {
            WheelSmoothing::On
        } else {
            WheelSmoothing::Off
        }),
        edge_effect: Some(if elastic.get() {
            EdgeEffect::Elastic
        } else {
            EdgeEffect::None
        }),
        pan_buttons: Some(PanButtons::MIDDLE),
        ..ScrollConfig::default()
    };
    let mut commands = Div::new()
        .row()
        .class("demo-controls")
        .child(action(
            cx.tr(if smooth.get() {
                "css-scroll-smooth"
            } else {
                "css-scroll-direct"
            }),
            "scroll-smooth",
            move || toggle_smooth.update(|value| *value = !*value),
        ))
        .child(action(
            cx.tr(if elastic.get() {
                "css-scroll-elastic"
            } else {
                "css-scroll-hard"
            }),
            "scroll-elastic",
            move || toggle_elastic.update(|value| *value = !*value),
        ));
    for (name, position) in [("css-scroll-top", 0.0), ("css-scroll-bottom", 10000.0)] {
        let reference = target.clone();
        let result_status = status.clone();
        commands = commands.child(action_node(cx.tr(name), name).on(
            EventKind::Click | EventKind::Shortcut,
            move |event| {
                event.stop();
                let request = event.scroll_to(
                    &reference,
                    ScrollToOptions {
                        y: Some(position),
                        behavior: ScrollBehavior::Auto,
                        ..ScrollToOptions::default()
                    },
                );
                let completed = result_status.clone();
                result_status.set("css-scroll-pending");
                if let Err(error) = event.tasks().spawn(async move {
                    completed.set(match request.await {
                        Ok(ScrollOutcome::Applied) => "css-scroll-applied",
                        Ok(ScrollOutcome::Unchanged) => "css-scroll-unchanged",
                        Err(error) => {
                            log::warn!("CSS demo scroll request: {error}");
                            "css-scroll-failed"
                        }
                    });
                }) {
                    log::warn!("CSS demo scroll observer: {error}");
                    result_status.set("css-scroll-failed");
                }
            },
        ));
    }
    super::card(cx, "css-scroll-title", "css-scroll-body")
        .child(commands)
        .child(Text::new(cx.tr(status.get())).class("muted"))
        .child(
            Div::new()
                .row()
                .class("demo-columns")
                .child(
                    Div::new()
                        .column()
                        .class("split")
                        .child(Text::new(cx.tr("css-scroll-auto")).class("card-title"))
                        .child(
                            scroll_rows(cx)
                                .class("scroll-chain-auto")
                                .bind(&target)
                                .scroll_config(config),
                        ),
                )
                .child(
                    Div::new()
                        .column()
                        .class("split")
                        .child(Text::new(cx.tr("css-scroll-contain")).class("card-title"))
                        .child(
                            scroll_rows(cx)
                                .class("scroll-chain-contain")
                                .scroll_config(config),
                        ),
                )
                .child(
                    Div::new()
                        .column()
                        .class("split")
                        .child(Text::new(cx.tr("css-scroll-none")).class("card-title"))
                        .child(
                            scroll_rows(cx)
                                .class("scroll-chain-none")
                                .scroll_config(config),
                        ),
                ),
        )
        .child(
            TextInput::new()
                .class("text-input")
                .placeholder(cx.tr("css-scroll-focus")),
        )
        .child(
            Div::new()
                .class("scroll-footer")
                .child(Text::new(cx.tr("css-scroll-footer"))),
        )
}

fn scroll_rows(cx: &Cx<'_>) -> Div {
    Div::new()
        .column()
        .class("scroll-viewport")
        .children((1..=24).map(|number| {
            Div::new().class("scroll-row").child(Text::new(
                cx.tr_with("css-scroll-row", ui_host::args![number]),
            ))
        }))
}

pub fn animation(cx: &mut Cx<'_>) -> Div {
    let visible = cx.use_signal(Id::str("presence-visible"), || true);
    let toggle = visible.clone();
    Div::new()
        .column()
        .class("acceptance-stack")
        .child(
            super::card(cx, "css-inheritance-title", "css-inheritance-body").child(
                Div::new()
                    .column()
                    .class("inheritance-stage")
                    .child(Text::new(cx.tr("css-inheritance-parent")))
                    .child(
                        Div::new()
                            .column()
                            .class("fixed-font-bridge")
                            .child(
                                Div::new()
                                    .class("inherited-ink")
                                    .child(Text::new(cx.tr("css-inheritance-child"))),
                            )
                            .child(
                                Div::new()
                                    .class("local-ink")
                                    .child(Text::new(cx.tr("css-inheritance-local"))),
                            ),
                    ),
            ),
        )
        .child(
            super::card(cx, "css-presence-title", "css-presence-body")
                .child(action(
                    cx.tr("css-presence-toggle"),
                    "presence-toggle",
                    move || toggle.update(|value| *value = !*value),
                ))
                .child(
                    Div::new()
                        .column()
                        .class("presence-stage")
                        .child_if(visible.get(), || {
                            Div::new()
                                .column()
                                .key("presence-card")
                                .class("presence-card")
                                .transition_classes(TransitionClasses::named("sample").appear(true))
                                .child(Text::new(cx.tr("css-presence-content")))
                                .child(
                                    TextInput::new()
                                        .key("presence-input")
                                        .class("text-input")
                                        .placeholder(cx.tr("css-presence-placeholder")),
                                )
                        }),
                ),
        )
}

pub fn password(cx: &mut Cx<'_>) -> Div {
    let revealed = cx.use_signal(Id::str("password-revealed"), || false);
    let toggle = revealed.clone();
    super::card(cx, "css-password-title", "css-password-body")
        .child(
            TextInput::new()
                .key("password-field")
                .class("text-input")
                .password(true)
                .obscured(!revealed.get())
                .placeholder(cx.tr("css-password-placeholder")),
        )
        .child(action(
            cx.tr(if revealed.get() {
                "css-password-hide"
            } else {
                "css-password-show"
            }),
            "password-reveal",
            move || toggle.update(|value| *value = !*value),
        ))
}
