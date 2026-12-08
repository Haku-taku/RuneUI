//! A window that shows the properties the CSS front end implements.
//!
//! The sheet is compiled at build time with `css_file!`, so this example also
//! exercises the compile-time path the todo demo uses. Composition still comes
//! from the view builder; the sheet owns colour, radius, opacity, padding, margin,
//! gap, alignment, sizing, position, overflow, cursor, pointer-events, font
//! variants, transitions, selectors, states, variables and media queries.
//!
//! Run: `cargo run --release -p ui-demo --example css`

#[path = "css/acceptance.rs"]
mod acceptance;

use ui_core::input::edit::{EditDecision, TextEditor};
use ui_host::{
    Align, Component, CssViewExt, Cx, Id, InlineStyle, Interactive, Keyed, LanguagePreference,
    NodeElement, Options, ParentElement, Provider, Signal, StyleEnv, Styled, ThemePreference, View,
    WindowCx, css_file, launch,
};

const EN: &str = include_str!("../locales/en-US/css.ftl");
const ZH: &str = include_str!("../locales/zh-CN/css.ftl");

fn main() {
    let sheet = StyleEnv::new().sheet(css_file!("examples/css.css"));
    let language = std::env::var("CSS_LOCALE").unwrap_or_else(|_| "zh-CN".into());
    let options = Options::new("CSS subset")
        .size(1000.0, 760.0)
        .min_size(760.0, 560.0)
        .fonts(["Segoe UI", "Noto Sans CJK SC"])
        .language(LanguagePreference::Fixed(vec![language]))
        .locales("en-US", &[("en-US", EN), ("zh-CN", ZH)])
        .stylesheet(sheet);
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| {
        let theme = window.signal(window.theme());
        let editor = window.signal(TextEditor::new(""));
        View::provide(Provider::theme(theme.clone()), Demo { theme, editor })
    }) {
        eprintln!("css: {error}");
        std::process::exit(1);
    }
}

#[derive(Clone, PartialEq, ui_host::Component)]
struct Demo {
    theme: Signal<ThemePreference>,
    editor: Signal<TextEditor>,
}

impl Component for Demo {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let selected = cx.use_signal(Id::str("css-section"), || 0usize);
        let active = selected.get();
        let keyboard = selected.clone();
        let mut shell = View::column()
            .fill()
            .class("demo-shell")
            .on(ui_core::EventKind::Shortcut, move |event| {
                if let Some(ui_core::ShortcutId(name)) = event.shortcut {
                    if let Some(index) = acceptance::SECTIONS.iter().position(|key| *key == name) {
                        event.stop();
                        keyboard.set(index);
                    }
                }
            })
            .child(View::text(cx.tr("css-title")).class("demo-heading"))
            .child(View::text(cx.tr("css-subtitle")).class("muted"));
        let mut tabs = View::row().class("demo-tabs");
        for (index, key) in acceptance::SECTIONS.iter().enumerate() {
            let select = selected.clone();
            shell = shell.window_shortcut(
                ui_core::KeyChord::new(
                    ui_core::Key::Function(index as u8 + 1),
                    ui_core::Modifiers::NONE,
                ),
                ui_core::ShortcutId(key),
            );
            let tab = acceptance::action(cx.tr(key), key, move || select.set(index));
            tabs = tabs.child(if active == index {
                tab.class("selected")
            } else {
                tab
            });
        }
        shell.child(tabs).child(
            View::column()
                .key(Id::str("css-page").with(active))
                .class("page")
                .grow()
                .child(match active {
                    1 => acceptance::composition(cx),
                    2 => acceptance::scrolling(cx),
                    3 => acceptance::animation(cx),
                    4 => View::column()
                        .gap(16.0)
                        .child(inputs(cx, self.editor.clone()))
                        .child(acceptance::password(cx)),
                    _ => self.basics(cx),
                }),
        )
    }
}

impl Demo {
    fn basics(&self, cx: &mut Cx<'_>) -> ui_host::Div {
        View::column().gap(16.0).child(
            View::row()
                .gap(16.0)
                .child(
                    View::column()
                        .class("split")
                        .gap(16.0)
                        .child(colours(cx))
                        .child(text_styles(cx))
                        .child(box_model(cx)),
                )
                .child(
                    View::column()
                        .class("split")
                        .gap(16.0)
                        .child(selectors(cx))
                        .child(variables(cx))
                        .child(media(cx, self.theme.clone()))
                        .child(states(cx)),
                ),
        )
    }
}

fn card(cx: &mut Cx<'_>, title: &str, body: &str) -> ui_host::Div {
    View::column()
        .class("card")
        .child(View::text(cx.tr(title)).class("card-title").font_size(15.0))
        .child(
            View::text(cx.tr(body))
                .class("muted")
                .class("card-description")
                .font_size(12.5),
        )
}

fn inputs(cx: &mut Cx<'_>, editor: Signal<TextEditor>) -> ui_host::Div {
    let reset = editor.clone();
    let value = editor.get().value().text.clone();
    let value = value.as_str();
    card(cx, "css-input-title", "css-input-body")
        .class("input-card")
        .child(
            View::row()
                .class("input-columns")
                .child(
                    View::column()
                        .class("split")
                        .class("input-group")
                        .child(View::text(cx.tr("css-input-local")).class("muted"))
                        .child(
                            ui_host::TextInput::new()
                                .node_id(Id::str("css-local-input"))
                                .class("text-input")
                                .class("multiline-input")
                                .multiline(true)
                                .placeholder(cx.tr("css-input-placeholder")),
                        ),
                )
                .child(
                    View::column()
                        .class("split")
                        .class("input-group")
                        .child(View::text(cx.tr("css-input-han")).class("muted"))
                        .child(
                            ui_host::TextInput::new()
                                .node_id(Id::str("css-han-input"))
                                .class("text-input")
                                .editor(editor)
                                .placeholder(cx.tr("css-input-han-placeholder"))
                                .input_filter(|proposal| {
                                    if proposal.after.text.chars().all(|character| {
                                        matches!(character as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0x20000..=0x323af)
                                    }) {
                                        EditDecision::Accept
                                    } else {
                                        EditDecision::Reject
                                    }
                                }),
                        ),
                ),
        )
        .child(
            View::row()
                .class("input-actions")
                .child(View::button(cx.tr("css-input-reset")).on_click(move || {
                    reset.update(|editor| { editor.set_text(""); });
                }))
                .child(View::text(cx.tr_with("css-input-committed", ui_host::args![value])).class("input-value")),
        )
}

fn colours(cx: &mut Cx<'_>) -> ui_host::Div {
    card(cx, "css-colors-title", "css-colors-body").child(
        View::row()
            .gap(8.0)
            .child(
                View::column()
                    .class("swatch")
                    .class("sky")
                    .child(View::text("sky")),
            )
            .child(
                View::column()
                    .class("swatch")
                    .class("mint")
                    .child(View::text("mint")),
            )
            .child(
                View::column()
                    .class("swatch")
                    .class("gradient")
                    .child(View::text("gradient")),
            )
            .child(
                View::column()
                    .class("swatch")
                    .class("amber")
                    .class("faded")
                    .child(View::text("amber")),
            ),
    )
}

fn text_styles(cx: &mut Cx<'_>) -> ui_host::Div {
    card(cx, "css-text-title", "css-text-body")
        // The metrics live on a hoverable container; the leaf inherits the value the
        // container is displaying, which is the path an animated inherited metric takes.
        .child(
            View::column()
                .class("text-display")
                .child(View::text(cx.tr("css-text-display"))),
        )
        .child(View::text(cx.tr("css-text-wrap")).class("text-body"))
        .child(View::text(cx.tr("css-text-clamp-body")).class("text-clamp"))
        .child(View::text(cx.tr("css-text-mono-body")).class("text-mono"))
        .child(View::text(cx.tr("css-text-numeric")).class("text-numeric"))
        .child(View::text(cx.tr("css-text-decor-body")).class("text-decor"))
        .child(
            View::row()
                .gap(12.0)
                .child(View::text(cx.tr("css-text-decor-solid")).class("text-decor-solid"))
                .child(View::text(cx.tr("css-text-decor-dotted")).class("text-decor-dotted"))
                .child(View::text(cx.tr("css-text-decor-dashed")).class("text-decor-dashed")),
        )
        .child(
            View::column()
                .class("text-decor-parent")
                .child(View::text(cx.tr("css-text-decor-layered")).class("text-decor-child")),
        )
}

fn box_model(cx: &mut Cx<'_>) -> ui_host::Div {
    card(cx, "css-box-title", "css-box-body")
        .child(
            View::column()
                .class("framed")
                .child(View::text(cx.tr("css-box-inner")).class("inset")),
        )
        .child(
            View::column()
                .class("outlined")
                .child(View::text(cx.tr("css-outline"))),
        )
        .child(
            View::column()
                .class("ratio-box")
                .child(View::text(cx.tr("css-ratio"))),
        )
        .child(
            View::column()
                .class("pattern-box")
                .child(View::text(cx.tr("css-pattern"))),
        )
}

fn states(cx: &mut Cx<'_>) -> ui_host::Div {
    card(cx, "css-state-title", "css-state-body")
        .child(
            View::row()
                .class("states-row")
                .gap(10.0)
                .child(View::button(cx.tr("css-hover-button")).on_click(|| {}))
                .child(
                    View::column()
                        .class("hover-card")
                        .child(View::text(cx.tr("css-hover"))),
                ),
        )
        .child(
            View::row()
                .gap(8.0)
                .child(
                    View::column()
                        .class("swatch")
                        .class("cursor-text")
                        .child(View::text(cx.tr("css-cursor-text"))),
                )
                .child(
                    View::column()
                        .class("swatch")
                        .class("cursor-move")
                        .child(View::text(cx.tr("css-cursor-move"))),
                ),
        )
        .child(
            View::column()
                .class("transform-card")
                .child(View::text("transform").class("card-title").font_size(13.0))
                .child(
                    View::text("rotate(-4deg) scale(1.06, 0.96)")
                        .class("muted")
                        .font_size(11.5),
                ),
        )
}

fn selectors(cx: &mut Cx<'_>) -> ui_host::Div {
    card(cx, "css-selectors-title", "css-selectors-body").child(
        View::column()
            .class("list")
            .child(row(cx, "css-row-first"))
            .child(row(cx, "css-row-hover"))
            .child(row(cx, "css-row-last")),
    )
}

fn row(cx: &mut Cx<'_>, key: &str) -> ui_host::Div {
    View::row()
        .class("row")
        .child(View::text(cx.tr(key)).class("row-label"))
}

fn variables(cx: &mut Cx<'_>) -> ui_host::Div {
    let accent = cx.use_signal(Id::str("css-accent"), InlineStyle::default);
    let alternate = InlineStyle::new(vec![ui_css::Declaration::Custom(
        ui_css::CustomPropertyDeclaration::new(
            "--accent".into(),
            ui_css::CustomPropertyValue::Tokens(
                ui_css::TokenList::parse("#0f766e").expect("valid accent token"),
            ),
        ),
    )]);
    let toggle_accent = {
        let accent = accent.clone();
        move || {
            accent.update(|block| {
                *block = if block.declarations().is_empty() {
                    alternate.clone()
                } else {
                    InlineStyle::default()
                };
            })
        }
    };
    card(cx, "css-vars-title", "css-vars-body")
        .css_signal(accent)
        .child(
            View::row()
                .gap(8.0)
                .child(
                    View::column()
                        .class("accent")
                        .child(View::text(cx.tr("css-accent"))),
                )
                .child(
                    View::column()
                        .class("fallback")
                        .child(View::text(cx.tr("css-fallback"))),
                ),
        )
        .child(
            View::stack()
                .height(44.0)
                .child(
                    View::row().fill().child(
                        View::button(cx.tr("css-hover-button"))
                            .grow()
                            .on_click(toggle_accent),
                    ),
                )
                .child(
                    View::column()
                        .class("badge")
                        .class("pass-through")
                        .justify_self(Align::End)
                        .align(Align::Center)
                        .child(View::text(cx.tr("css-badge"))),
                ),
        )
}

fn media(cx: &mut Cx<'_>, theme: Signal<ThemePreference>) -> ui_host::Div {
    let toggle = move || {
        theme.update(|preference| {
            *preference = match preference {
                ThemePreference::Dark => ThemePreference::Light,
                _ => ThemePreference::Dark,
            };
        });
    };
    card(cx, "css-media-title", "css-media-body")
        .child(View::button(cx.tr("css-toggle")).on_click(toggle))
}
