use ui_core::{Color, layout::Len};
use ui_css::{ComputedStyle, Origin, SizeValue, StyleSheet, Token, VariableSet};

fn resolve(source: &str, variables: &VariableSet, parent: Option<&ComputedStyle>) -> ComputedStyle {
    let sheet = StyleSheet::parse(&format!(".sample {{ {source} }}"), Origin::App)
        .expect("declarations parse");
    let elements = [ui_css::ElementMeta {
        classes: &[ui_css::Symbol::of("sample")],
        ..Default::default()
    }];
    let tree = ui_css::SelectorTree::new(&elements, &[None]).unwrap();
    ComputedStyle::cascade(
        &[&sheet],
        tree.element(0).unwrap(),
        &Default::default(),
        variables,
        parent,
    )
}

#[test]
fn substitution_preserves_tokens_and_invalid_winners_before_computing_lengths() {
    let variables = VariableSet::new()
        .with("--size", Token::Length(20.0))
        .with("--number", Token::Number(10.0))
        .with("--wrong", Token::Number(5.0));
    let parent = resolve("color: red; font-size: 12px", &variables, None);
    let style = resolve(
        "width: 2em; font-size: 3px; font-size: calc(var(--size) + 2px); \
         padding: var(--missing, 2px 4px 6px); \
         border: 7px solid red; border: var(--absent); border-width: 3px; \
         color: blue; color: var(--wrong, green); \
         margin: var(--missing, var(--also-missing, 1px 5px));",
        &variables,
        Some(&parent),
    );
    assert_eq!(style.font_size, Some(22.0));
    assert_eq!(style.width, Some(SizeValue::Length(Len::Px(44.0))));
    let padding = style.padding.expect("expanded padding");
    assert_eq!(
        (padding.top, padding.right, padding.bottom, padding.left),
        (Len::Px(2.0), Len::Px(4.0), Len::Px(6.0), Len::Px(4.0))
    );
    assert_eq!(style.border_style, Some(ui_css::BorderStyle::None));
    assert_eq!(style.border_width, Some(3.0));
    assert_eq!(style.color, parent.color);
    assert_eq!(style.margin.expect("nested fallback").left, Len::Px(5.0));
    for source in [
        "width: 70px; width: var(--number)px",
        "width: 70px; width: var(--missing,)",
        "width: 70px; width: var(--wrong, 30px)",
    ] {
        assert_eq!(
            resolve(source, &variables, None).width,
            Some(SizeValue::Auto),
            "{source}"
        );
    }
    assert_eq!(
        resolve("width: var(--missing,) 30px", &variables, None).width,
        Some(SizeValue::Length(Len::Px(30.0)))
    );
    assert_eq!(
        resolve("color: var(--missing, red)", &variables, None).color,
        Some(Color::from_rgba8(255, 0, 0, 255))
    );
    assert_eq!(
        resolve(r"width: calc(v\61 r(--size) + 2px)", &variables, None).width,
        Some(SizeValue::Length(Len::Px(22.0)))
    );
    assert_eq!(
        resolve("width: var(--SIZE, 9px)", &variables, None).width,
        Some(SizeValue::Length(Len::Px(9.0)))
    );
    let transitions = resolve("transition: opacity 1s", &variables, None);
    let inherited = resolve(
        "transition: var(--missing, inherit)",
        &variables,
        Some(&transitions),
    );
    assert_eq!(inherited.transition_list(), transitions.transition_list());
    let invalid = resolve(
        "transition: opacity 1s; transition: var(--missing)",
        &variables,
        None,
    );
    assert_eq!(
        invalid.transition_duration,
        Some(ui_css::TransitionTimes::default())
    );
    let invalid_variables = VariableSet::new().with("--size", Token::Length(f32::NAN));
    assert_eq!(
        resolve("width: var(--size, 8px)", &invalid_variables, None).width,
        Some(SizeValue::Length(Len::Px(8.0)))
    );
}

#[test]
fn custom_properties_inherit_computed_tokens_and_isolate_cycles_from_fallbacks() {
    let variables = VariableSet::new()
        .with("--base", Token::Length(90.0))
        .with("--legacy", Token::Length(11.0))
        .with("--blocked", Token::Length(99.0));
    let parent = resolve(
        "--base: 10px; --alias: calc(var(--base) + 2px); \
         --unit: 2em; --copied: var(--legacy); --blocked: 40px; \
         --initial: 25px; font-size: 5px; color: blue;",
        &variables,
        None,
    );
    let child_variables = variables.clone().with("--legacy", Token::Length(77.0));
    let child = resolve(
        "--base: 30px; --blocked: INITIAL; --initial: unset; --unit: inherit; \
         width: var(--alias); height: var(--base); font-size: 8px; \
         padding: var(--unit); margin: var(--copied); \
         min-width: var(--blocked, 7px); max-width: var(--initial);",
        &child_variables,
        Some(&parent),
    );
    assert_eq!(child.width, Some(SizeValue::Length(Len::Px(12.0))));
    assert_eq!(child.height, Some(SizeValue::Length(Len::Px(30.0))));
    assert_eq!(child.padding.as_ref().unwrap().left, Len::Px(16.0));
    assert_eq!(child.margin.as_ref().unwrap().left, Len::Px(11.0));
    assert_eq!(child.min_width, Some(Len::Px(7.0)));
    assert_eq!(child.max_width, Some(Len::Px(25.0)));
    let grandchild = resolve(
        "width: var(--blocked, 6px); height: var(--base);",
        &variables,
        Some(&child),
    );
    assert_eq!(grandchild.width, Some(SizeValue::Length(Len::Px(6.0))));
    assert_eq!(grandchild.height, Some(SizeValue::Length(Len::Px(30.0))));
    let cyclic = resolve(
        "--good: 18px; --first: var(--good, var(--second)); --second: var(--first); \
         --self: var(--self, 20px); --safe: var(--first, 9px); \
         --diamond: var(--good) var(--safe) var(--good); --empty: ; \
         --blocked: 40px; --blocked: var(--missing); \
         width: var(--safe); height: var(--self, 4px); padding: var(--diamond); \
         min-width: var(--blocked, 8px); margin: var(--empty, 7px) 3px; \
         max-width: var(--empty, 55px);",
        &variables,
        Some(&parent),
    );
    assert_eq!(cyclic.width, Some(SizeValue::Length(Len::Px(9.0))));
    assert_eq!(cyclic.height, Some(SizeValue::Length(Len::Px(4.0))));
    let padding = cyclic.padding.unwrap();
    assert_eq!(
        (padding.top, padding.right, padding.bottom),
        (Len::Px(18.0), Len::Px(9.0), Len::Px(18.0))
    );
    assert_eq!(cyclic.min_width, Some(Len::Px(8.0)));
    assert_eq!(cyclic.margin.unwrap().left, Len::Px(3.0));
    assert_eq!(cyclic.max_width, Some(Len::Auto));
    for name in ["--first", "--second", "--self", "--blocked"] {
        assert!(
            cyclic.custom_properties.get(name.into()).is_none(),
            "{name}"
        );
    }
    assert!(cyclic.custom_properties.get("--empty".into()).is_some());
    let root_keywords = resolve(
        "--base: inherit; --legacy: unset; width: var(--base, 2px); height: var(--legacy, 3px)",
        &variables,
        None,
    );
    assert_eq!(root_keywords.width, Some(SizeValue::Length(Len::Px(2.0))));
    assert_eq!(root_keywords.height, Some(SizeValue::Length(Len::Px(3.0))));
    let boundaries = resolve(
        "--number: 10; --copy: var(--number); --bad: var(--copy)px; \
         --colour: red; --wrong: 5; --Case: 21px; \
         width: var(--bad); color: var(--wrong, red); \
         height: var(--case, var(--Case));",
        &variables,
        Some(&parent),
    );
    assert_eq!(boundaries.width, Some(SizeValue::Auto));
    assert_eq!(boundaries.color, parent.color);
    assert_eq!(boundaries.height, Some(SizeValue::Length(Len::Px(21.0))));
    let mut chain = String::from("--value-0: 13px;");
    for index in 1..2048 {
        chain.push_str(&format!("--value-{index}: var(--value-{});", index - 1));
    }
    chain.push_str("width: var(--value-2047);");
    assert_eq!(
        resolve(&chain, &variables, None).width,
        Some(SizeValue::Length(Len::Px(13.0)))
    );
    let sheet = StyleSheet::parse(
        ".parent { --size: 80px; } .child.hot { --size: 12px; } \
         .child { --size: 30px; width: var(--size); } \
         .child.hot { --size: 14px; }",
        Origin::App,
    )
    .unwrap();
    let parent_classes = [ui_css::Symbol::of("parent")];
    let child_classes = [ui_css::Symbol::of("child"), ui_css::Symbol::of("hot")];
    let path = [
        ui_css::ElementMeta {
            classes: &parent_classes,
            ..Default::default()
        },
        ui_css::ElementMeta {
            classes: &child_classes,
            ..Default::default()
        },
    ];
    let tree = ui_css::SelectorTree::new(&path, &[None, Some(0)]).unwrap();
    let cascaded = ui_css::cascade_tree(
        &[&sheet],
        tree.element(1).unwrap(),
        &Default::default(),
        &variables,
        None,
    );
    assert_eq!(cascaded.width, Some(SizeValue::Length(Len::Px(14.0))));
}
