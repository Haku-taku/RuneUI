use ui_core::layout::Len;
use ui_css::{
    ComputedStyle, ElementMeta, Origin, SizeValue, StyleContext, StyleSheet, Symbol, VariableSet,
};

#[test]
fn font_units_use_the_winning_font_and_keep_root_context_through_fixed_parents() {
    let sheet = StyleSheet::parse(
        ".root { width: 2em; font-size: 2rem; }\n\
         .parent { padding: 1em; width: 2em; font-size: 12px; }\n\
         .child { width: calc(2em + 1rem + 10%); font-size: 3em; font-size: 150%; }\n\
         .inherit { width: inherit; font-size: 2em; }\n\
         .signed { letter-spacing: calc(1em - 20px); text-indent: -1rem; }",
        Origin::App,
    )
    .expect("font units parse");
    let classes = [
        Symbol::of("root"),
        Symbol::of("parent"),
        Symbol::of("child"),
        Symbol::of("inherit"),
    ];
    let context = StyleContext::default();
    let variables = VariableSet::new();
    let resolve = |class, parent: Option<&ComputedStyle>| {
        let elements = [ElementMeta {
            classes: std::slice::from_ref(class),
            ..Default::default()
        }];
        let tree = ui_css::SelectorTree::new(&elements, &[None]).unwrap();
        ComputedStyle::cascade(
            &[&sheet],
            tree.element(0).unwrap(),
            &context,
            &variables,
            parent,
        )
    };
    let root = resolve(&classes[0], None);
    assert_eq!(root.font_size, Some(28.0));
    assert_eq!(root.width, Some(SizeValue::Length(Len::Px(56.0))));
    let parent = resolve(&classes[1], Some(&root));
    assert_eq!(parent.font_size, Some(12.0));
    assert_eq!(parent.width, Some(SizeValue::Length(Len::Px(24.0))));
    assert_eq!(
        parent.padding.as_ref().map(|value| &value.top),
        Some(&Len::Px(12.0))
    );
    let child = resolve(&classes[2], Some(&parent));
    assert_eq!(child.font_size, Some(18.0));
    let Some(SizeValue::Length(width)) = &child.width else {
        panic!("computed width")
    };
    assert_eq!(width.resolve(None), None);
    assert_eq!(width.resolve(Some(200.0)), Some(84.0));
    let inherited = resolve(&classes[3], Some(&parent));
    assert_eq!(inherited.font_size, Some(24.0));
    assert_eq!(inherited.width, parent.width);
    let signed = resolve(&Symbol::of("signed"), Some(&parent));
    assert_eq!(signed.font_size, Some(12.0));
    assert_eq!(signed.letter_spacing, Some(-8.0));
    assert_eq!(signed.text_indent, Some(-28.0));
}
