//! The three front ends must agree: builder, compiled sheet and runtime text.

use ui_core::layout::{Len, LenInsets, Position};
use ui_core::{Color, Corners, Easing};
use ui_css::value::specified;
use ui_css::value::specified::LengthPercentage as SpecifiedLength;
use ui_css::{
    AlignItems, AlignSelf, AspectRatio, BackgroundImage, BorderStyle, BoxShadow, ColorScheme,
    Compound, ComputedStyle, DecorationLines, ElementMeta, GradientAxis, GrowValue, MediaQuery,
    Origin, OverflowValue, PropertyId, PseudoClass, Selector, ShadowLayer, SizeValue, StateSet,
    StyleContext, StyleSheet, Symbol, Token, Transition, TransitionShorthand, VariableSet,
    Visibility,
};
use ui_css_macro::{css, css_file};

const COMPILED_THEME: ui_css::CompiledSheet = css_file!("tests/fixtures/theme.css");

fn variables() -> VariableSet {
    VariableSet::new().with(
        "--accent",
        Token::Colour(Color::from_rgba8(0x2f, 0x6f, 0x4f, 255)),
    )
}

fn builder() -> StyleSheet {
    StyleSheet::builder(Origin::App)
        .layer_order([
            ui_css::LayerName::parse("components").unwrap(),
            ui_css::LayerName::parse("app").unwrap(),
        ])
        .layer(ui_css::LayerName::parse("components").unwrap(), |layer| {
            layer
                .anonymous_layer(|layer| {
                    layer.rule(Selector::class("button"), |rule| rule.opacity(0.2))
                })
                .media(MediaQuery::min_width(600.0), |layer| {
                    layer
                        .layer(ui_css::LayerName::parse("tokens.base").unwrap(), |layer| {
                            layer.rule(Selector::class("button"), |rule| rule.opacity(0.4))
                        })
                        .media(MediaQuery::color_scheme(ColorScheme::Dark), |layer| {
                            layer.layer(
                                ui_css::LayerName::parse(r"tokens\.base").unwrap(),
                                |layer| {
                                    layer.rule(Selector::class("button"), |rule| rule.opacity(0.6))
                                },
                            )
                        })
                })
        })
        .rule(Selector::class("button"), |rule| {
            let mut rule = rule
                .box_sizing(ui_css::BoxSizing::BorderBox)
                .scroll_behavior(ui_css::ScrollBehaviorValue::Smooth)
                .overscroll_behavior_x(ui_css::OverscrollBehavior::Contain)
                .overscroll_behavior_y(ui_css::OverscrollBehavior::None)
                .transform(specified::TransformList::new([
                    specified::TransformOperation::Translate {
                        x: SpecifiedLength::Pct(50.0).plus(SpecifiedLength::Em(-1.0)),
                        y: SpecifiedLength::Px(0.0),
                    },
                    specified::TransformOperation::Translate {
                        x: SpecifiedLength::Px(0.0),
                        y: SpecifiedLength::Rem(2.0),
                    },
                    specified::TransformOperation::Scale { x: 1.2, y: 0.8 },
                    specified::TransformOperation::Rotate(specified::Angle {
                        value: 10.0,
                        unit: specified::AngleUnit::Degrees,
                    }),
                ]))
                .transform_origin(specified::TransformOrigin {
                    x: SpecifiedLength::Pct(50.0),
                    y: SpecifiedLength::Pct(100.0),
                });
            for (name, source) in [
                ("--local-accent", " var(--accent)"),
                ("--empty", ""),
                ("--reset", "initial"),
                ("--parent", "inherit"),
                ("--default", "unset"),
            ] {
                rule = rule.declare(ui_css::Declaration::Custom(
                    ui_css::CustomPropertyDeclaration::new(
                        name.into(),
                        ui_css::CustomPropertyValue::Tokens(
                            ui_css::TokenList::parse(source).unwrap(),
                        ),
                    ),
                ));
            }
            rule.declare(ui_css::Declaration::Pending(
                ui_css::PendingDeclaration::new(
                    ui_css::DeclarationId::Property(PropertyId::BackgroundColor),
                    ui_css::TokenList::parse(" var(--accent)").expect("valid token data"),
                ),
            ))
            .color(Color::rgba(0.5, 0.5, 0.5, 0.0))
            .background_image(BackgroundImage::linear(
                Color::rgba(0.0, 1.0, 0.0, 0.25),
                Color::rgba(0.25, 0.25, 0.75, 0.5),
                GradientAxis::Horizontal,
            ))
            .border_radius(Corners::all(6.0))
            .border_width(2.0)
            .border_style(BorderStyle::Solid)
            .border_color(Color::WHITE)
            .outline_width(2.0)
            .outline_style(BorderStyle::Solid)
            .outline_color(ui_css::ColorValue::CurrentColor)
            .outline_offset(4.0)
            .box_shadow(BoxShadow::Layers(vec![
                ShadowLayer::new(3.0, 4.0, 8.0)
                    .spread(2.0)
                    .colour(Color::from_rgba8(0x10, 0x20, 0x30, 255)),
                ShadowLayer::new(-2.0, -3.0, 5.0)
                    .colour(Color::rgba(0.5, 0.5, 0.5, 1.0))
                    .inset(),
            ]))
            .visibility(Visibility::Visible)
            .text_decoration(DecorationLines::UNDERLINE)
            .text_decoration_style(ui_css::TextDecorationStyle::Wavy)
            .font_size(SpecifiedLength::Rem(1.0).plus(SpecifiedLength::Px(2.0)))
            .padding(specified::Insets::new(
                SpecifiedLength::Rem(0.5).maximum(SpecifiedLength::Px(12.0)),
                SpecifiedLength::Em(0.5),
                SpecifiedLength::Rem(0.5).maximum(SpecifiedLength::Px(12.0)),
                SpecifiedLength::Em(0.5),
            ))
            .margin(LenInsets::new(
                Len::Auto,
                Len::Px(4.0),
                Len::Auto,
                Len::Px(4.0),
            ))
            .position(Position::Relative)
            .inset(LenInsets::new(
                Len::Px(5.0),
                Len::Px(3.0),
                Len::Px(5.0),
                Len::Px(3.0),
            ))
            .left(Len::Px(7.0))
            .overflow_x(OverflowValue::Hidden)
            .overflow_y(OverflowValue::Scroll)
            .z_index(4)
            .align_items(AlignItems::Center)
            .align_self(AlignSelf::Start)
            .justify_self(AlignSelf::End)
            .flex_grow(GrowValue::Weight(2.0))
            .flex_shrink(0.5)
            .flex_basis(SizeValue::Length(Len::Px(20.0)))
            .gap(12.0)
            .width(specified::Size::Length(
                SpecifiedLength::Pct(100.0).plus(
                    SpecifiedLength::Em(1.0)
                        .plus(SpecifiedLength::Px(4.0))
                        .scaled(-1.0),
                ),
            ))
            .aspect_ratio(AspectRatio::new(16.0 / 9.0))
            .interpolate_size(ui_css::InterpolateSize::AllowKeywords)
            .min_width(Len::Px(120.0))
            .max_width(Len::Pct(50.0))
            .transition(
                PropertyId::BackgroundColor,
                Transition::new(0.1, Easing::Cubic(0.33, 0.0, 0.67, 1.0)),
            )
            .transition(PropertyId::Opacity, Transition::new(0.2, Easing::EaseOut))
            .transition(
                PropertyId::BoxShadow,
                Transition::new(0.4, Easing::Cubic(0.25, 0.1, 0.25, 1.0)),
            )
            .transition(PropertyId::Transform, Transition::new(0.3, Easing::Linear))
            .transition(
                PropertyId::TransformOrigin,
                Transition::new(0.6, Easing::Linear),
            )
            .transition(
                TransitionShorthand::Outline,
                Transition::new(0.35, Easing::Cubic(0.25, 0.1, 0.25, 1.0)),
            )
            .transition(
                PropertyId::OutlineOffset,
                Transition::new(0.45, Easing::Linear),
            )
        })
        .rule(
            Selector::new(
                Compound::class("button")
                    .with_class("primary")
                    .pseudo(PseudoClass::Hover),
            ),
            |rule| {
                rule.background_color(Color::rgba(1.0, 0.5, 0.0, 0.9))
                    .opacity(0.9)
                    .visibility(Visibility::Hidden)
                    .place_self_axes(AlignSelf::Center, AlignSelf::End)
            },
        )
        .rule(
            Selector::id("composer")
                .child(Compound::class("button").pseudo(PseudoClass::FocusVisible)),
            |rule| {
                rule.border_radius(Corners::all(4.0))
                    .border_color(ui_css::ColorValue::CurrentColor)
                    .cursor(ui_core::CursorShape::PointingHand)
            },
        )
        .rule(Selector::class("dashed"), |rule| {
            rule.border_style(BorderStyle::Dashed)
        })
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
        viewport: Some(ui_core::foundation::geom::Size::new(800.0, 600.0)),
    };
    let parents: Vec<_> = (0..path.len()).map(|index| index.checked_sub(1)).collect();
    let tree = ui_css::SelectorTree::new(path, &parents).unwrap();
    ComputedStyle::cascade(
        sheets,
        tree.element(path.len() - 1).unwrap(),
        &context,
        &variables(),
        None,
    )
}

#[test]
fn pseudo_targets_preserve_declaration_owners_without_turning_nesting_into_pseudo_matching() {
    let sheet =
        StyleSheet::parse(include_str!("fixtures/pseudo-targets.css"), Origin::App).unwrap();
    const COMPILED: ui_css::CompiledSheet = css_file!("tests/fixtures/pseudo-targets.css");
    assert_eq!(sheet.rules, COMPILED.sheet().rules);
    let classes = [Symbol::of("host"), Symbol::of("field")];
    let nodes = [
        ElementMeta {
            classes: &classes[..1],
            ..Default::default()
        },
        ElementMeta {
            classes: &classes[1..],
            states: StateSet::FOCUS
                .union(StateSet::HOVER)
                .union(StateSet::FIRST_CHILD),
            ..Default::default()
        },
        ElementMeta::default(),
    ];
    let tree = ui_css::SelectorTree::new(&nodes, &[None, Some(0), Some(1)]).unwrap();
    let field = tree.element(1).unwrap();
    let context = StyleContext {
        color_scheme: ColorScheme::Dark,
        ..Default::default()
    };
    let plan = ui_css::__private::CascadePlan::new(&[&sheet], &context);
    let before = [ui_css::PseudoState {
        kind: ui_css::PseudoElement::Before,
        states: StateSet::NONE,
    }];
    let target = ui_css::MatchTarget::new(field, &before);
    let plain = plan.matching(field).resolve(&variables(), None);
    assert_eq!(plain.color, Some(Color::rgb(0.0, 0.0, 1.0)));
    assert_eq!(plain.opacity, Some(0.4));
    assert_eq!(plain.min_width, None);
    assert_eq!(plain.width, None);
    assert_eq!(plain.padding, None);
    assert_eq!(plain.max_width, Some(Len::Px(17.0)));
    let resolved = plan.matching_target(target).resolve(&variables(), None);
    assert_eq!(resolved.color, Some(Color::WHITE));
    assert_eq!(resolved.opacity, Some(0.6));
    assert_eq!(resolved.min_width, Some(Len::Px(11.0)));
    assert_eq!(resolved.min_height, None);
    assert_eq!(resolved.width, Some(SizeValue::Length(Len::Px(15.0))));
    assert_eq!(resolved.height, Some(SizeValue::Length(Len::Px(16.0))));
    assert_eq!(resolved.padding, None);
    assert_eq!(resolved.margin, Some(LenInsets::all(7.0)));
    let hovered = [ui_css::PseudoState {
        states: StateSet::HOVER.union(StateSet::ACTIVE),
        ..before[0]
    }];
    let hovered_style = plan
        .matching_target(ui_css::MatchTarget::new(field, &hovered))
        .resolve(&variables(), None);
    assert_eq!(hovered_style.min_width, Some(Len::Px(18.0)));
    assert_eq!(hovered_style.min_height, Some(Len::Px(12.0)));
    assert_eq!(hovered_style.max_width, Some(Len::Px(13.0)));
    let focused = [ui_css::PseudoState {
        states: StateSet::FOCUS.union(StateSet::ACTIVE),
        ..before[0]
    }];
    assert_eq!(
        plan.matching_target(ui_css::MatchTarget::new(field, &focused))
            .resolve(&variables(), None)
            .max_width,
        None
    );
    for (kind, opacity, color) in [
        (ui_css::PseudoElement::After, 0.7, Color::WHITE),
        (
            ui_css::PseudoElement::Placeholder,
            0.4,
            Color::from_rgba8(0, 128, 0, 255),
        ),
    ] {
        let path = [ui_css::PseudoState {
            kind,
            states: StateSet::NONE,
        }];
        let style = plan
            .matching_target(ui_css::MatchTarget::new(field, &path))
            .resolve(&variables(), None);
        assert_eq!(style.opacity, Some(opacity));
        assert_eq!(style.color, Some(color));
        if kind == ui_css::PseudoElement::After {
            assert_eq!(style.min_height, Some(Len::Px(20.0)));
        }
        if kind == ui_css::PseudoElement::Placeholder {
            assert_eq!(
                (
                    style.font_size,
                    style.width,
                    style.padding,
                    style.transform,
                    style.line_height
                ),
                (Some(23.0), None, None, None, None),
                "placeholder applicability runs after substitution without admitting box or inline-layout properties"
            );
        }
    }
    let marker = [
        before[0],
        ui_css::PseudoState {
            kind: ui_css::PseudoElement::Marker,
            states: StateSet::NONE,
        },
    ];
    let marker_style = plan
        .matching_target(ui_css::MatchTarget::new(field, &marker))
        .resolve(&variables(), None);
    assert_eq!(marker_style.max_height, Some(Len::Px(14.0)));
    assert_eq!(marker_style.opacity, None);
    assert_eq!(
        plan.matching(tree.element(0).unwrap())
            .resolve(&variables(), None)
            .opacity,
        Some(0.8)
    );
    let after = [ui_css::PseudoState {
        kind: ui_css::PseudoElement::After,
        states: StateSet::NONE,
    }];
    assert_eq!(
        plan.matching_target(ui_css::MatchTarget::new(tree.element(2).unwrap(), &after))
            .resolve(&variables(), None)
            .opacity,
        Some(0.9)
    );
    let inline = ui_css::InlineStyle::new(vec![ui_css::Declaration::Opacity(
        ui_css::Value::Literal(0.99),
    )]);
    let authored = ui_core::style::AuthoredStyle {
        color: Some(Color::BLACK),
        ..Default::default()
    };
    let inherited = plan
        .matching(field)
        .resolve_with_inline(&inline, &variables(), None);
    assert_eq!(inherited.opacity, Some(0.99));
    let isolated = plan.matching_target(target).resolve_with_authored(
        &inline,
        &variables(),
        Some(&inherited),
        &authored,
    );
    assert_eq!(isolated.opacity, Some(0.6));
    assert_eq!(isolated.color, Some(Color::WHITE));
    let inherited_sheet = StyleSheet::parse(
        ".field { color: red; --opacity: 0.3; } .field::before { opacity: var(--opacity); }",
        Origin::App,
    )
    .unwrap();
    let inherited = ui_css::MatchedDeclarations::matching(&[&inherited_sheet], field, &context)
        .resolve(&variables(), None);
    let pseudo =
        ui_css::MatchedDeclarations::matching_target(&[&inherited_sheet], target, &context)
            .resolve_with_authored(&inline, &variables(), Some(&inherited), &authored);
    assert_eq!(pseudo.color, Some(Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(pseudo.opacity, Some(0.3));
    let typed_selector = Selector::class("field").with_pseudo(ui_css::PseudoCompound {
        kind: ui_css::PseudoElement::Before,
        pseudos: vec![PseudoClass::Hover],
        functions: vec![],
    });
    const TYPED_COMPILED: ui_css::CompiledSheet = css!(".field::before:hover { opacity: 0.5; }");
    let typed = StyleSheet::builder(Origin::App)
        .rule(typed_selector.clone(), |rule| rule.opacity(0.5))
        .build();
    assert_eq!(typed.rules, TYPED_COMPILED.sheet().rules);
    let runtime_typed =
        StyleSheet::parse(".field::before:hover { opacity: 0.5; }", Origin::App).unwrap();
    assert_eq!(typed.rules, runtime_typed.rules);
    assert!(typed_selector.matches_target(ui_css::MatchTarget::new(field, &hovered)));
    assert!(!typed_selector.matches(field));
    assert_eq!(
        typed_selector.specificity(),
        ui_css::Specificity {
            ids: 0,
            classes: 2,
            types: 1
        }
    );
    for source in [
        ".field::before::after { opacity: 0.5; }",
        ".field::marker::before { opacity: 0.5; }",
        ".field::before > .child { opacity: 0.5; }",
        ".field::before .child { opacity: 0.5; }",
        ".field::before.disabled { opacity: 0.5; }",
        ".field::before:disabled { opacity: 0.5; }",
        ".field::before:not(.field) { opacity: 0.5; }",
        ".field::before:has(.child) { opacity: 0.5; }",
        ".field:not(::before) { opacity: 0.5; }",
        ".field:has(::before) { opacity: 0.5; }",
        "@scope (.field::before) { .field { opacity: 0.5; } }",
        "@scope (.field) to (.field::after) { .field { opacity: 0.5; } }",
    ] {
        assert!(StyleSheet::parse(source, Origin::App).is_err(), "{source}");
    }
}

#[test]
fn relational_selectors_keep_anchor_scope_parent_and_argument_specificity_separate() {
    let sheet = StyleSheet::parse(
        include_str!("fixtures/relational-selectors.css"),
        Origin::App,
    )
    .unwrap();
    const COMPILED: ui_css::CompiledSheet = css_file!("tests/fixtures/relational-selectors.css");
    assert_eq!(sheet.rules, COMPILED.sheet().rules);
    let classes: Vec<_> = ["anchor", "branch", "leaf", "peer", "blocked", "other"]
        .into_iter()
        .map(Symbol::of)
        .collect();
    let node = |index| ElementMeta {
        classes: &classes[index..index + 1],
        ..Default::default()
    };
    let elements = [
        node(5),
        node(0),
        node(1),
        node(1),
        node(1),
        node(2),
        node(3),
        node(3),
        node(2),
    ];
    let parents = [
        None,
        Some(0),
        Some(1),
        Some(1),
        Some(1),
        Some(4),
        Some(0),
        Some(0),
        Some(7),
    ];
    let tree = ui_css::SelectorTree::new(&elements, &parents).unwrap();
    let style = ComputedStyle::cascade(
        &[&sheet],
        tree.element(1).unwrap(),
        &Default::default(),
        &variables(),
        None,
    );
    assert_eq!(style.opacity, Some(0.2));
    assert_eq!(style.width, None);
    assert_eq!(style.height, Some(SizeValue::Length(Len::Px(3.0))));
    assert_eq!(style.min_width, Some(Len::Px(4.0)));
    assert_eq!(style.max_width, Some(Len::Px(5.0)));
    assert_eq!(style.min_height, Some(Len::Px(6.0)));
    assert_eq!(style.max_height, None);
    assert_eq!(style.color, Some(Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(style.padding, Some(LenInsets::all(8.0)));
    assert_eq!(style.margin, Some(LenInsets::all(9.0)));
    assert_eq!(style.border_width, None);
    assert_eq!(style.outline_width, Some(11.0));
    assert_eq!(
        style,
        ComputedStyle::cascade(
            &[COMPILED.sheet()],
            tree.element(1).unwrap(),
            &Default::default(),
            &variables(),
            None
        )
    );
    let anchor_style = |path: &[ElementMeta<'_>]| {
        let parents: Vec<_> = (0..path.len()).map(|index| index.checked_sub(1)).collect();
        let tree = ui_css::SelectorTree::new(path, &parents).unwrap();
        ComputedStyle::cascade(
            &[&sheet],
            tree.element(0).unwrap(),
            &Default::default(),
            &variables(),
            None,
        )
    };
    assert_eq!(anchor_style(&[node(0), node(2)]).opacity, Some(0.4));
    assert_eq!(anchor_style(&[node(0), node(0)]).opacity, Some(0.6));
    assert_eq!(
        anchor_style(&[node(0), node(5)]).max_height,
        Some(Len::Px(7.0))
    );
    assert_eq!(anchor_style(&[node(0), node(4)]).min_height, None);
    assert_eq!(resolve(&[&sheet], &[node(0)]).opacity, None);
    assert_eq!(resolve(&[&sheet], &[node(0)]).max_height, None);
    let isolated = [node(5), node(0), node(1), node(3), node(2)];
    let isolated_tree =
        ui_css::SelectorTree::new(&isolated, &[None, Some(0), Some(1), Some(0), Some(3)]).unwrap();
    assert_eq!(
        ComputedStyle::cascade(
            &[&sheet],
            isolated_tree.element(1).unwrap(),
            &Default::default(),
            &variables(),
            None
        )
        .opacity,
        None
    );
    for source in [
        ".anchor:has() { opacity: 0.5; }",
        ".anchor:has(.leaf, :unknown()) { opacity: 0.5; }",
        ".anchor:has(.branch:has(.leaf)) { opacity: 0.5; }",
        ".anchor:has(:not(:has(.leaf))) { opacity: 0.5; }",
        ".anchor:has(::before) { opacity: 0.5; }",
    ] {
        assert!(StyleSheet::parse(source, Origin::App).is_err(), "{source}");
    }
    let forgiving = StyleSheet::parse(".anchor:has(:is(:has(*), .leaf)) { opacity: 0.7; } .anchor:has(:where(:has(*))) { opacity: 0.8; }", Origin::App).unwrap();
    assert_eq!(resolve(&[&forgiving], &[node(0), node(2)]).opacity, None);
    let path = [node(0), node(2)];
    let tree = ui_css::SelectorTree::new(&path, &[None, Some(0)]).unwrap();
    assert_eq!(
        ComputedStyle::cascade(
            &[&forgiving],
            tree.element(0).unwrap(),
            &Default::default(),
            &variables(),
            None
        )
        .opacity,
        Some(0.7)
    );
}

#[test]
fn nested_scopes_bind_start_to_outer_context_and_body_to_each_valid_root() {
    let sheet = StyleSheet::parse(include_str!("fixtures/nested-scope.css"), Origin::App).unwrap();
    const COMPILED: ui_css::CompiledSheet = css_file!("tests/fixtures/nested-scope.css");
    assert_eq!(sheet.rules, COMPILED.sheet().rules);
    let classes: Vec<_> = [
        "parent", "scope", "content", "limit", "zone", "host", "branch",
    ]
    .into_iter()
    .map(Symbol::of)
    .collect();
    let node = |index| ElementMeta {
        classes: &classes[index..index + 1],
        ..Default::default()
    };
    assert_eq!(resolve(&[&sheet], &[node(0), node(1)]).opacity, Some(0.2));
    assert_eq!(
        resolve(&[&sheet], &[node(0), node(1), node(2)]).opacity,
        Some(0.4)
    );
    assert_eq!(
        resolve(&[&sheet], &[node(0), node(1), node(3), node(2)]).opacity,
        Some(0.6)
    );
    let length = |value| Some(SizeValue::Length(Len::Px(value)));
    for sheet in [&sheet, COMPILED.sheet()] {
        assert_eq!(
            resolve(&[sheet], &[node(0), node(1)]).margin,
            Some(LenInsets::all(2.0))
        );
        let style = resolve(&[sheet], &[node(0), node(1), node(2)]);
        assert_eq!(style.width, length(9.0));
        assert_eq!(style.height, length(8.0));
        assert_eq!(style.padding, Some(LenInsets::all(3.0)));
        assert_eq!(
            resolve(&[sheet], &[node(1), node(1), node(3), node(2)]).min_width,
            Some(Len::Px(7.0))
        );
        assert_eq!(
            resolve(&[sheet], &[node(1), node(1), node(6), node(2)]).max_width,
            Some(Len::Px(12.0))
        );
        assert_eq!(
            resolve(&[sheet], &[node(4), node(5), node(1), node(2)]).min_height,
            Some(Len::Px(11.0))
        );
        assert_eq!(
            resolve(&[sheet], &[node(4), node(1)]).max_height,
            Some(Len::Px(13.0))
        );
        assert_eq!(resolve(&[sheet], &[node(4), node(1)]).opacity, Some(0.3));
        assert_eq!(
            resolve(&[sheet], &[node(4), node(1), node(2)]).max_height,
            None
        );
        assert_eq!(resolve(&[sheet], &[node(0), node(1)]).width, length(15.0));
        assert_eq!(resolve(&[sheet], &[node(0), node(5), node(1)]).width, None);
    }
}

#[test]
fn sibling_nesting_matches_logical_order_and_backtracks_across_relations() {
    const SOURCE: &str = ".a { + .b { opacity: 0.2; } ~ .c { opacity: 0.3; } } \
        .a + .b { color: red; } .a ~ .c { color: blue; } \
        .a + .b .leaf { opacity: 0.4; } .a ~ .b ~ .c { opacity: 0.5; } \
        .c { + & { width: 6px; } } .a + .b ~ .c { height: 7px; }";
    let sheet = StyleSheet::parse(SOURCE, Origin::App).unwrap();
    let compiled = css!(
        ".a { + .b { opacity: 0.2; } ~ .c { opacity: 0.3; } } .a + .b { color: red; } .a ~ .c { color: blue; } .a + .b .leaf { opacity: 0.4; } .a ~ .b ~ .c { opacity: 0.5; } .c { + & { width: 6px; } } .a + .b ~ .c { height: 7px; }"
    );
    assert_eq!(sheet.rules, compiled.sheet().rules);
    let classes = [
        Symbol::of("a"),
        Symbol::of("b"),
        Symbol::of("c"),
        Symbol::of("leaf"),
    ];
    let elements = [
        ElementMeta::default(),
        ElementMeta {
            classes: &classes[0..1],
            ..Default::default()
        },
        ElementMeta {
            classes: &classes[1..2],
            ..Default::default()
        },
        ElementMeta {
            classes: &classes[3..4],
            ..Default::default()
        },
        ElementMeta {
            classes: &classes[1..2],
            ..Default::default()
        },
        ElementMeta {
            classes: &classes[2..3],
            ..Default::default()
        },
        ElementMeta {
            classes: &classes[2..3],
            ..Default::default()
        },
    ];
    let parents = [None, Some(0), Some(0), Some(2), Some(0), Some(0), Some(0)];
    let tree = ui_css::SelectorTree::new(&elements, &parents).unwrap();
    for sheet in [&sheet, compiled.sheet()] {
        let resolve = |index| {
            ComputedStyle::cascade(
                &[sheet],
                tree.element(index).unwrap(),
                &Default::default(),
                &variables(),
                None,
            )
        };
        assert_eq!(resolve(2).opacity, Some(0.2));
        assert_eq!(resolve(2).color, Some(Color::rgb(1.0, 0.0, 0.0)));
        assert_eq!(resolve(3).opacity, Some(0.4));
        assert_eq!(resolve(4).opacity, None);
        assert_eq!(resolve(5).opacity, Some(0.5));
        assert_eq!(resolve(5).color, Some(Color::rgb(0.0, 0.0, 1.0)));
        assert_eq!(resolve(5).width, None);
        assert_eq!(
            resolve(5).height,
            Some(ui_css::SizeValue::Length(ui_core::layout::Len::Px(7.0)))
        );
        assert_eq!(
            resolve(6).width,
            Some(ui_css::SizeValue::Length(ui_core::layout::Len::Px(6.0)))
        );
    }
}

#[test]
fn authored_nesting_keeps_declaration_runs_and_rebinds_after_parent_edits() {
    const COMPILED: ui_css::CompiledSheet =
        css!(".root { opacity: 0.1; &.active { opacity: 0.2; } opacity: 0.3; }");
    let source = ".root { opacity: 0.1; &.active { opacity: 0.2; } opacity: 0.3; }";
    let mut parsed = StyleSheet::parse(source, Origin::App).unwrap();
    assert_eq!(parsed.rules, COMPILED.sheet().rules);
    assert_eq!(
        parsed.rules.len(),
        1,
        "one authored style rule, not flattened declaration runs"
    );
    let ui_css::SheetRule::Style(rule) = &mut parsed.rules[0] else {
        panic!("authored root")
    };
    assert_eq!(rule.declarations.len(), 1);
    assert_eq!(rule.rules.len(), 2);
    assert!(matches!(
        rule.rules[1],
        ui_css::SheetRule::NestedDeclarations(_)
    ));
    let ui_css::SheetRule::Style(nested) = &rule.rules[0] else {
        panic!("authored nested style")
    };
    assert_eq!(nested.selectors[0].parts()[0].1.nesting, 1);
    assert!(
        nested.selectors[0].nesting_parent().is_none(),
        "authored selector is not bound to its old parent"
    );
    let old_classes = [Symbol::of("root"), Symbol::of("active")];
    let new_classes = [Symbol::of("edited"), Symbol::of("active")];
    let old = ElementMeta {
        classes: &old_classes,
        ..ElementMeta::default()
    };
    let edited = ElementMeta {
        classes: &new_classes,
        ..ElementMeta::default()
    };
    assert_eq!(resolve(&[&parsed], &[old]).opacity, Some(0.2));
    let mut replacement = parsed.clone();
    let ui_css::SheetRule::Style(rule) = &mut replacement.rules[0] else {
        panic!("replacement root")
    };
    rule.selectors = vec![Selector::class("edited")];
    assert_eq!(resolve(&[&replacement], &[edited]).opacity, Some(0.2));
    assert_eq!(resolve(&[&replacement], &[old]).opacity, None);
    assert_eq!(resolve(&[COMPILED.sheet()], &[old]).opacity, Some(0.2));
    let grouped = StyleSheet::parse(
        ".root { @media (min-width: 600px) { opacity: 0.4; } opacity: 0.5; }",
        Origin::App,
    )
    .unwrap();
    let ui_css::SheetRule::Style(rule) = &grouped.rules[0] else {
        panic!("group root")
    };
    assert!(
        rule.declarations.is_empty(),
        "declarations after a leading group cannot move before it"
    );
    assert!(matches!(rule.rules[0], ui_css::SheetRule::Media { .. }));
    assert!(matches!(
        rule.rules[1],
        ui_css::SheetRule::NestedDeclarations(_)
    ));
    assert_eq!(resolve(&[&grouped], &[old]).opacity, Some(0.5));
}

#[test]
fn nesting_preserves_parent_specificity_order_and_group_context() {
    const NESTED: ui_css::CompiledSheet = css!(
        r#"
        .root, #unused {
            opacity: 0.1;
            & { opacity: 0.2; }
            opacity: 0.3;
            @media (min-width: 600px) {
                opacity: 0.4;
                @layer inner {
                    > .label { opacity: 0.5; }
                }
            }
            .label { opacity: 0.6; }
            .context &.active { opacity: 0.7; }
            && { color: red; }
        }
        .root.active { opacity: 0.8; }
        .root .label { opacity: 0.9; }
    "#
    );
    let source = r#"
        .root, #unused {
            opacity: 0.1;
            & { opacity: 0.2; }
            opacity: 0.3;
            @media (min-width: 600px) {
                opacity: 0.4;
                @layer inner { > .label { opacity: 0.5; } }
            }
            .label { opacity: 0.6; }
            .context &.active { opacity: 0.7; }
            && { color: red; }
        }
        .root.active { opacity: 0.8; }
        .root .label { opacity: 0.9; }
    "#;
    let parsed = StyleSheet::parse(source, Origin::App).unwrap();
    assert_eq!(parsed.rules, NESTED.sheet().rules);
    let root_classes = [Symbol::of("root")];
    let label_classes = [Symbol::of("label")];
    let context_classes = [Symbol::of("context")];
    let active_classes = [Symbol::of("root"), Symbol::of("active")];
    let root = ElementMeta {
        classes: &root_classes,
        ..ElementMeta::default()
    };
    let label = ElementMeta {
        classes: &label_classes,
        ..ElementMeta::default()
    };
    assert_eq!(resolve(&[&parsed], &[root]).opacity, Some(0.2));
    assert_eq!(resolve(&[&parsed], &[root, label]).opacity, Some(0.6));
    assert_eq!(
        resolve(
            &[&parsed],
            &[
                ElementMeta {
                    classes: &context_classes,
                    ..ElementMeta::default()
                },
                ElementMeta {
                    classes: &active_classes,
                    ..ElementMeta::default()
                },
            ]
        )
        .opacity,
        Some(0.7)
    );
    let ordered = StyleSheet::parse(
        ".root { opacity: 0.1; & { opacity: 0.2; } opacity: 0.3; }",
        Origin::App,
    )
    .unwrap();
    assert_eq!(resolve(&[&ordered], &[root]).opacity, Some(0.3));
    let ui_css::SheetRule::Style(root_rule) = &parsed.rules[0] else {
        panic!("root rule")
    };
    let ui_css::SheetRule::Style(rule) = &root_rule.rules[5] else {
        panic!("repeated parent selector")
    };
    let parents = std::sync::Arc::from(root_rule.selectors.clone());
    assert_eq!(
        rule.selectors[0]
            .bind_nesting(Some(&parents))
            .specificity()
            .ids,
        2
    );
    let grouped = StyleSheet::parse(
        ".root { @media (min-width: 600px) { @layer inner { > .label { opacity: 0.5; } } } }",
        Origin::App,
    )
    .unwrap();
    assert_eq!(resolve(&[&grouped], &[root, label]).opacity, Some(0.5));
    assert_eq!(
        resolve(&[&grouped], &[root, root, label]).opacity,
        Some(0.5)
    );
    assert_eq!(resolve(&[&grouped], &[label]).opacity, None);
    let other = ElementMeta::default();
    assert_eq!(resolve(&[&grouped], &[root, other, label]).opacity, None);
    let conditional = StyleSheet::parse(
        ".root { @media (min-width: 600px) { opacity: 0.4; } }",
        Origin::App,
    )
    .unwrap();
    assert_eq!(resolve(&[&conditional], &[root]).opacity, Some(0.4));
    let repeated = StyleSheet::parse(".root { && { opacity: 0.5; } }", Origin::App).unwrap();
    assert_eq!(resolve(&[&repeated], &[root]).opacity, Some(0.5));
    assert_eq!(resolve(&[&repeated], &[label]).opacity, None);
}

#[test]
fn selector_functions_keep_style_parent_and_syntactic_nesting_context() {
    const COMPILED: ui_css::CompiledSheet = css!(
        r#"
        & { opacity: 0.1; }
        :is(&) { opacity: 0.2; }
        .root, #unused {
            :is(&, .other):not(.blocked) { opacity: 0.3; }
            :where(&).weak { opacity: 0.4; }
            :is(:unknown(&), .escaped) { opacity: 0.5; }
            :where(.descendant, :unknown("&")) { opacity: 0.6; }
            :is(::before, .pseudo-safe) { opacity: 0.7; }
            :is(:unknown(), ::before) { opacity: 0.8; }
        }
        .root.weak { opacity: 0.9; }
    "#
    );
    let source = r#"
        & { opacity: 0.1; }
        :is(&) { opacity: 0.2; }
        .root, #unused {
            :is(&, .other):not(.blocked) { opacity: 0.3; }
            :where(&).weak { opacity: 0.4; }
            :is(:unknown(&), .escaped) { opacity: 0.5; }
            :where(.descendant, :unknown("&")) { opacity: 0.6; }
            :is(::before, .pseudo-safe) { opacity: 0.7; }
            :is(:unknown(), ::before) { opacity: 0.8; }
        }
        .root.weak { opacity: 0.9; }
    "#;
    let parsed = StyleSheet::parse(source, Origin::App).unwrap();
    assert_eq!(parsed.rules, COMPILED.sheet().rules);
    let ui_css::SheetRule::Style(rule) = &parsed.rules[2] else {
        panic!("style parent")
    };
    let parents = std::sync::Arc::from(rule.selectors.clone());
    let specificities: Vec<_> = rule
        .rules
        .iter()
        .filter_map(|rule| match rule {
            ui_css::SheetRule::Style(rule) => {
                Some(rule.selectors[0].bind_nesting(Some(&parents)).specificity())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        specificities[0],
        ui_css::Specificity {
            ids: 1,
            classes: 1,
            types: 0
        }
    );
    assert_eq!(
        specificities[1],
        ui_css::Specificity {
            ids: 0,
            classes: 1,
            types: 0
        }
    );
    assert_eq!(
        specificities[2],
        ui_css::Specificity {
            ids: 0,
            classes: 1,
            types: 0
        }
    );
    let root_classes = [Symbol::of("root")];
    let root = ElementMeta {
        classes: &root_classes,
        ..ElementMeta::default()
    };
    let plain = ElementMeta::default();
    assert_eq!(resolve(&[&parsed], &[plain]).opacity, Some(0.2));
    assert_eq!(resolve(&[&parsed], &[plain, plain]).opacity, None);
    for (classes, nested, expected) in [
        (vec!["root"], false, Some(0.3)),
        (vec!["root", "blocked"], false, Some(0.2)),
        (vec!["root", "weak"], false, Some(0.3)),
        (vec!["escaped"], false, Some(0.5)),
        (vec!["descendant"], false, Some(0.2)),
        (vec!["descendant"], true, Some(0.6)),
        (vec!["pseudo-safe"], true, Some(0.7)),
    ] {
        let classes: Vec<_> = classes.into_iter().map(Symbol::of).collect();
        let element = ElementMeta {
            classes: &classes,
            ..ElementMeta::default()
        };
        let path = if nested {
            vec![root, element]
        } else {
            vec![element]
        };
        assert_eq!(resolve(&[&parsed], &path).opacity, expected, "{classes:?}");
    }
    let scoped = StyleSheet::parse(
        "@scope (.root) { & { opacity: 0.4; } :is(&) > .leaf { opacity: 0.5; } }",
        Origin::App,
    )
    .unwrap();
    assert_eq!(resolve(&[&scoped], &[plain, root]).opacity, Some(0.4));
    let leaf_classes = [Symbol::of("leaf")];
    let leaf = ElementMeta {
        classes: &leaf_classes,
        ..ElementMeta::default()
    };
    assert_eq!(resolve(&[&scoped], &[plain, root, leaf]).opacity, Some(0.5));
    let zero = StyleSheet::parse("* { opacity: 0.3; } & { opacity: 0.4; }", Origin::App).unwrap();
    assert_eq!(resolve(&[&zero], &[plain]).opacity, Some(0.4));
    assert_eq!(resolve(&[&zero], &[plain, plain]).opacity, Some(0.3));
    let ui_css::SheetRule::Style(rule) = &zero.rules[1] else {
        panic!("root reference")
    };
    assert_eq!(
        rule.selectors[0].specificity(),
        ui_css::Specificity::default()
    );
    let complex = StyleSheet::parse(
        ".root, #unused { :is(.context &, &.active):not(.blocked) > .leaf { opacity: 0.5; } }",
        Origin::App,
    )
    .unwrap();
    let context_classes = [Symbol::of("context")];
    let context = ElementMeta {
        classes: &context_classes,
        ..ElementMeta::default()
    };
    assert_eq!(
        resolve(&[&complex], &[context, root, leaf]).opacity,
        Some(0.5)
    );
    assert_eq!(resolve(&[&complex], &[plain, root, leaf]).opacity, None);
    let role = StyleSheet::parse(
        ".root { @button:is(:unknown(&), .escaped) { opacity: 0.6; } }",
        Origin::App,
    )
    .unwrap();
    let escaped_classes = [Symbol::of("escaped")];
    let escaped = ElementMeta {
        role: Some(Symbol::of("button")),
        classes: &escaped_classes,
        ..ElementMeta::default()
    };
    assert_eq!(resolve(&[&role], &[escaped]).opacity, Some(0.6));
    assert!(StyleSheet::parse(":not(.root, :unknown()) { opacity: 0.5; }", Origin::App).is_err());
}

#[test]
fn same_sheet_through_three_front_ends_resolves_equal() {
    let built = builder();
    let compiled = COMPILED_THEME;
    let parsed = StyleSheet::parse(include_str!("fixtures/theme.css"), Origin::App)
        .expect("the fixture is in the subset");

    assert_eq!(built.rules, compiled.sheet().rules);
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
        let from_macro = resolve(&[compiled.sheet()], path);
        let from_runtime = resolve(&[&parsed], path);
        assert_eq!(from_builder, from_macro);
        assert_eq!(from_builder, from_runtime);
    }

    // The literal form is the same macro with the source embedded instead of read.
    const PROBE: &str = ".probe { --size: 2em; --border: 2px solid red; opacity: calc(1 / 2); padding: clamp(4px, 10%, 12px) calc((10% + 2px) / 2); width: calc(var(--size, 1em) + 2px); border: var(--border, 2px solid red); }";
    let probe = css!(
        r#".probe { --size: 2em; --border: 2px solid red; opacity: calc(1 / 2); padding: clamp(4px, 10%, 12px) calc((10% + 2px) / 2); width: calc(var(--size, 1em) + 2px); border: var(--border, 2px solid red); }"#
    );
    let parsed_probe = StyleSheet::parse(PROBE, Origin::App).expect("the probe is in the subset");
    assert_eq!(probe.sheet().rules, parsed_probe.rules);
    let probe_classes = [Symbol::of("probe")];
    let probe_path = [ElementMeta {
        classes: &probe_classes,
        ..Default::default()
    }];
    assert_eq!(
        resolve(&[probe.sheet()], &probe_path),
        resolve(&[&parsed_probe], &probe_path)
    );
}

#[test]
fn every_declaration_shape_survives_the_compile_time_front_end() {
    const SOURCE: &str = r#"
.full {
    overscroll-behavior: var(--boundary, contain none);
    overscroll-behavior-x: var(--horizontal, auto);
    overscroll-behavior-y: inherit;
    pointer-events: none;
    background-color: var(--missing, #010203);
    font-variation-settings: "opsz" 18, "FILL" 1;
    font-feature-settings: "tnum" 1, "liga" off, "kern" 1, "calt" 1, "salt" 1;
    font-kerning: none;
    font-variant-ligatures: no-common-ligatures historical-ligatures;
    font-variant-caps: all-small-caps;
    font-variant-numeric: tabular-nums slashed-zero;
    font-variant-east-asian: jis04 full-width ruby;
    font-variant-position: sub;
    line-height: 1.5;
    transition-property: background-color, opacity;
    transition-duration: 100ms, 200ms;
    transition-timing-function: steps(4, jump-both), ease-in-out;
    transition-delay: 10ms, 20ms;
}
.variant-shorthand {
    font-variant: small-caps tabular-nums super;
    overflow-wrap: var(--wrap, break-word);
    word-wrap: anywhere;
    word-wrap: var(--wrap, break-word);
}
"#;
    let compiled = css!(
        r#"
.full {
    overscroll-behavior: var(--boundary, contain none);
    overscroll-behavior-x: var(--horizontal, auto);
    overscroll-behavior-y: inherit;
    pointer-events: none;
    background-color: var(--missing, #010203);
    font-variation-settings: "opsz" 18, "FILL" 1;
    font-feature-settings: "tnum" 1, "liga" off, "kern" 1, "calt" 1, "salt" 1;
    font-kerning: none;
    font-variant-ligatures: no-common-ligatures historical-ligatures;
    font-variant-caps: all-small-caps;
    font-variant-numeric: tabular-nums slashed-zero;
    font-variant-east-asian: jis04 full-width ruby;
    font-variant-position: sub;
    line-height: 1.5;
    transition-property: background-color, opacity;
    transition-duration: 100ms, 200ms;
    transition-timing-function: steps(4, jump-both), ease-in-out;
    transition-delay: 10ms, 20ms;
}
.variant-shorthand {
    font-variant: small-caps tabular-nums super;
    overflow-wrap: var(--wrap, break-word);
    word-wrap: anywhere;
    word-wrap: var(--wrap, break-word);
}
"#
    );
    let parsed =
        StyleSheet::parse(SOURCE, Origin::App).expect("the declaration fixture is in the subset");

    assert_eq!(
        compiled.sheet().rules,
        parsed.rules,
        "the generated constructors preserve every declaration form"
    );
}
