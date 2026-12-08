use ui_core::layout::Len;
use ui_css::{Declaration, Origin, SizeValue, StyleSheet};

fn style_rule(rule: &ui_css::SheetRule) -> &ui_css::Rule {
    let ui_css::SheetRule::Style(rule) = rule else {
        panic!("style rule");
    };
    rule
}

#[test]
fn mixed_math_keeps_its_dimension_and_defers_the_percentage_basis() {
    for (expression, at_200, at_400) in [
        ("calc(100% - 20px)", 180.0, 380.0),
        ("calc((50% + 10px) * 2 / 4)", 55.0, 105.0),
        ("min(240px, 80%)", 160.0, 240.0),
        ("max(120px, 80%)", 160.0, 320.0),
        ("clamp(80px, 50%, 160px)", 100.0, 160.0),
        ("clamp(120px, 50%, 80px)", 120.0, 120.0),
        ("calc(100% - (50% + 20px))", 80.0, 180.0),
        ("calc(0 * (100% - 20px))", 0.0, 0.0),
    ] {
        let sheet = StyleSheet::parse(&format!(".sample {{ width: {expression}; }}"), Origin::App)
            .unwrap_or_else(|error| panic!("{expression}: {error}"));
        let computed = ui_css::ComputedStyle::resolve(
            &style_rule(&sheet.rules[0]).declarations,
            &ui_css::VariableSet::new(),
            None,
        );
        let Some(SizeValue::Length(length)) = computed.width else {
            panic!("computed length")
        };
        assert_eq!(length.resolve(None), None, "{expression}");
        assert_eq!(length.resolve(Some(200.0)), Some(at_200), "{expression}");
        assert_eq!(length.resolve(Some(400.0)), Some(at_400), "{expression}");
    }
}

#[test]
fn constant_math_preserves_dimensions_and_operator_precedence() {
    for (declaration, expected) in [
        ("width: calc(2px + 3px * 4)", Len::Px(14.0)),
        ("width: calc((2px + 3px) * 4)", Len::Px(20.0)),
        ("width: calc(20px / 2 / 2)", Len::Px(5.0)),
        ("width: min(12px, max(4px, 8px))", Len::Px(8.0)),
        ("width: CLAMP(4px, 16px, 12px)", Len::Px(12.0)),
        ("width: clamp(20px, 16px, 12px)", Len::Px(20.0)),
        ("width: calc(80% - 20%)", Len::Pct(60.0)),
        ("width: calc(2 * min(10%, 20%))", Len::Pct(20.0)),
        ("width: calc(8px/**/ + /**/2px)", Len::Px(10.0)),
    ] {
        let sheet = StyleSheet::parse(&format!(".sample {{ {declaration}; }}"), Origin::App)
            .unwrap_or_else(|error| panic!("{declaration}: {error}"));
        assert_eq!(
            style_rule(&sheet.rules[0]).declarations,
            [Declaration::Width(SizeValue::Length(expected).into())],
            "{declaration}"
        );
    }
    let sheet = StyleSheet::parse(".sample { opacity: calc((1 + 2) / 4); }", Origin::App)
        .expect("number expressions use the same precedence rules");
    assert_eq!(
        style_rule(&sheet.rules[0]).declarations,
        [Declaration::Opacity(0.75.into())]
    );
}

#[test]
fn invalid_math_is_rejected_without_leaking_partial_declarations() {
    for expression in [
        "calc(1px + 2)",
        "calc(0 + 2px)",
        "calc(0)",
        "calc(1px * 2px)",
        "calc(1px / 2px)",
        "calc(1px / 0)",
        "calc(1px +2px)",
        "calc(1px+ 2px)",
        "calc(1px/**/+/**/2px)",
        "calc(1px + )",
        "calc(1px 2px)",
        "min()",
        "min(1px,)",
        "clamp(1px, 2px)",
        "clamp(1px, 2px, 3px, 4px)",
        "calc(1e38px * 1e38)",
        "calc(infinity * 1px)",
    ] {
        assert!(
            StyleSheet::parse(&format!(".sample {{ width: {expression}; }}"), Origin::App).is_err(),
            "{expression}"
        );
    }
    let (sheet, diagnostics) = StyleSheet::parse_lenient(
        ".sample { padding: 2px calc(1px + 2); opacity: max(0.25, 0.5); }",
        Origin::App,
    );
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        style_rule(&sheet.rules[0]).declarations,
        [Declaration::Opacity(0.5.into())]
    );
}
