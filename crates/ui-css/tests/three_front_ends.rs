//! The three front ends must agree: builder, compiled sheet and runtime text.

use ui_core::{Color, Corners, Easing, Insets};
use ui_css::{
    ColorScheme, Compound, ComputedStyle, ElementMeta, MediaQuery, Origin, PropertyId, PseudoClass,
    Selector, StateSet, StyleContext, StyleSheet, Symbol, Token, Transition, VariableSet, var,
};
use ui_css_macro::{css, css_file};

fn variables() -> VariableSet {
    VariableSet::new().with(
        "--accent",
        Token::Colour(Color::from_rgba8(0x2f, 0x6f, 0x4f, 255)),
    )
}

fn builder() -> StyleSheet {
    StyleSheet::builder(Origin::App)
        .rule(Selector::class("button"), |rule| {
            rule.background_color(var("--accent"))
                .border_radius(Corners::all(6.0))
                .padding(Insets::new(12.0, 8.0, 12.0, 8.0))
                .transition(
                    PropertyId::BackgroundColor,
                    Transition::new(0.1, Easing::Linear),
                )
                .transition(PropertyId::Opacity, Transition::new(0.2, Easing::EaseOut))
        })
        .rule(
            Selector::new(
                Compound::class("button")
                    .with_class("primary")
                    .pseudo(PseudoClass::Hover),
            ),
            |rule| {
                rule.background_color(Color::from_rgba8(0x2f, 0x6f, 0x4f, 255))
                    .opacity(0.9)
            },
        )
        .rule(
            Selector::id("composer")
                .child(Compound::class("button").pseudo(PseudoClass::FocusVisible)),
            |rule| {
                rule.border_radius(Corners::all(4.0))
                    .cursor(ui_core::CursorShape::PointingHand)
            },
        )
        .rule_in(
            MediaQuery::color_scheme(ColorScheme::Dark).and(MediaQuery::min_width(600.0)),
            Selector::class("button"),
            |rule| rule.background_color(Color::from_rgba8(0x10, 0x18, 0x20, 255)),
        )
        .build()
}

fn resolve(sheets: &[&StyleSheet], path: &[ElementMeta<'_>]) -> ComputedStyle {
    let context = StyleContext {
        color_scheme: ColorScheme::Dark,
        reduced_motion: false,
        viewport: Some(ui_core::geom::Size::new(800.0, 600.0)),
    };
    ComputedStyle::cascade(sheets, path, &context, &variables(), None)
}

#[test]
fn same_sheet_through_three_front_ends_resolves_equal() {
    let built = builder();
    let compiled = css_file!("tests/fixtures/theme.css");
    let parsed = StyleSheet::parse(include_str!("fixtures/theme.css"), Origin::App)
        .expect("the fixture is in the subset");

    assert_eq!(built.rules, compiled.rules);
    assert_eq!(built.rules, parsed.rules);

    let button = Symbol::of("button");
    let primary = Symbol::of("primary");
    let composer = Symbol::of("composer");
    let primary_classes = [button, primary];
    let button_classes = [button];

    let hovered = [ElementMeta {
        type_name: Some(button),
        classes: &primary_classes,
        states: StateSet::HOVER,
        ..ElementMeta::default()
    }];
    let focused = [
        ElementMeta {
            type_name: Some(composer),
            id: Some(composer),
            classes: &[],
            ..ElementMeta::default()
        },
        ElementMeta {
            type_name: Some(button),
            classes: &button_classes,
            states: StateSet::FOCUS_VISIBLE,
            ..ElementMeta::default()
        },
    ];

    for path in [&hovered[..], &focused[..]] {
        let from_builder = resolve(&[&built], path);
        let from_macro = resolve(&[compiled], path);
        let from_runtime = resolve(&[&parsed], path);
        assert_eq!(from_builder, from_macro);
        assert_eq!(from_builder, from_runtime);
    }

    // The literal form is the same macro with the source embedded instead of read.
    const PROBE: &str = ".probe { opacity: 0.5; padding: 4px 2px; }";
    let probe = css!(r#".probe { opacity: 0.5; padding: 4px 2px; }"#);
    assert_eq!(
        probe.rules,
        StyleSheet::parse(PROBE, Origin::App)
            .expect("the probe is in the subset")
            .rules
    );
}
