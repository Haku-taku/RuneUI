//! Origin, specificity and source order deciding which declarations apply.

use crate::computed::ComputedStyle;
use crate::matching::{MatchTarget, SelectorElement, Specificity};
use crate::media::StyleContext;
use crate::property::Declaration;
use crate::sheet::{Origin, ScopeId, Selector, SheetRule, StyleSheet};
use crate::symbol::Symbol;
use crate::variable::VariableSet;

/// One matching declaration with everything the cascade orders it by, lowest first.
struct Candidate<'a> {
    key: (Origin, usize, Specificity, u16, usize, usize),
    declaration: &'a Declaration,
}

/// The declarations that match one element, in cascade order.
///
/// The style pass keeps this between resolves so a changed parent value only
/// re-applies the declarations; selector matching runs again only when the element,
/// its ancestry or the media context moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchedDeclarations {
    declarations: Vec<Declaration>,
    element: bool,
    pseudo: bool,
    placeholder: bool,
}

impl MatchedDeclarations {
    /// Resolve an element-owned normal inline block after the matched rules.
    pub fn resolve_with_inline(
        &self,
        inline: &crate::sheet::InlineStyle,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> ComputedStyle {
        self.resolve_with_authored(inline, variables, parent, &Default::default())
    }

    /// Resolve matched and inline CSS with the element's original builder inputs.
    pub fn resolve_with_authored(
        &self,
        inline: &crate::sheet::InlineStyle,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
        authored: &ui_core::style::AuthoredStyle,
    ) -> ComputedStyle {
        self.resolve_with_context(inline, variables, parent, authored, Default::default())
    }

    pub fn resolve_with_context(
        &self,
        inline: &crate::sheet::InlineStyle,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
        authored: &ui_core::style::AuthoredStyle,
        formatting: ui_core::style::FormattingContext,
    ) -> ComputedStyle {
        if self.element {
            let initial = ui_core::style::AuthoredStyle::default();
            ComputedStyle::resolve_applicable(
                self.declarations
                    .iter()
                    .chain(inline.declarations().iter().filter(|_| !self.pseudo)),
                variables,
                parent,
                if self.pseudo { &initial } else { authored },
                formatting,
                |declaration| !self.placeholder || declaration.applies_to_placeholder(),
            )
        } else {
            ComputedStyle::default()
        }
    }

    /// Find the declarations that apply to one logical element.
    pub fn matching<Element: SelectorElement>(
        sheets: &[&StyleSheet],
        element: Element,
        context: &StyleContext,
    ) -> Self {
        CascadePlan::new(sheets, context).matching(element)
    }

    pub fn matching_target<Element: SelectorElement>(
        sheets: &[&StyleSheet],
        target: MatchTarget<'_, Element>,
        context: &StyleContext,
    ) -> Self {
        CascadePlan::new(sheets, context).matching_target(target)
    }

    /// Resolve the matched declarations against this element's inherited values.
    pub fn resolve(
        &self,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> ComputedStyle {
        if self.element {
            self.resolve_with_context(
                &Default::default(),
                variables,
                parent,
                &Default::default(),
                Default::default(),
            )
        } else {
            ComputedStyle::default()
        }
    }
}

#[derive(Default)]
struct Layer {
    name: Option<Symbol>,
    children: Vec<usize>,
}

struct PlannedRule {
    origin: Origin,
    scope: Option<ScopeId>,
    at_scope: Option<std::sync::Arc<Vec<ScopeRegion>>>,
    layer: usize,
    selectors: std::sync::Arc<[Selector]>,
    declarations: Vec<Declaration>,
}

#[derive(Clone, Debug)]
struct ScopeRegion {
    start: Vec<Selector>,
    end: Vec<Selector>,
}

/// Context-dependent merge data used by the platform's bounded cache.
#[doc(hidden)]
pub struct CascadePlan {
    rules: Vec<PlannedRule>,
}

impl CascadePlan {
    pub fn new(sheets: &[&StyleSheet], context: &StyleContext) -> Self {
        let mut layers: Vec<Layer> = Vec::new();
        let mut roots = std::collections::HashMap::new();
        let mut plan = Self { rules: Vec::new() };
        for sheet in sheets {
            let root = *roots.entry(sheet.origin).or_insert_with(|| {
                let root = layers.len();
                layers.push(Layer::default());
                root
            });
            let mut stack = vec![(
                sheet.rules.iter(),
                root,
                None::<std::sync::Arc<Vec<ScopeRegion>>>,
                None::<std::sync::Arc<[Selector]>>,
            )];
            while let Some((rules, parent, at_scope, selectors)) = stack.last_mut() {
                let parent = *parent;
                let at_scope = at_scope.clone();
                let selectors = selectors.clone();
                let Some(rule) = rules.next() else {
                    stack.pop();
                    continue;
                };
                match rule {
                    SheetRule::Style(rule) => {
                        let bound: std::sync::Arc<[Selector]> = rule
                            .selectors
                            .iter()
                            .map(|selector| selector.bind_nesting(selectors.as_ref()))
                            .collect();
                        if !rule.declarations.is_empty() {
                            plan.rules.push(PlannedRule {
                                origin: sheet.origin,
                                scope: sheet.scope,
                                at_scope: at_scope.clone(),
                                layer: parent,
                                selectors: bound.clone(),
                                declarations: rule.declarations.clone(),
                            });
                        }
                        stack.push((rule.rules.iter(), parent, at_scope, Some(bound)));
                    }
                    SheetRule::NestedDeclarations(declarations) => {
                        if let Some(selectors) = selectors {
                            plan.rules.push(PlannedRule {
                                origin: sheet.origin,
                                scope: sheet.scope,
                                at_scope: at_scope.clone(),
                                layer: parent,
                                selectors,
                                declarations: declarations.clone(),
                            });
                        }
                    }
                    SheetRule::Media { condition, rules } => {
                        if condition.matches(context) {
                            stack.push((rules.iter(), parent, at_scope, selectors));
                        }
                    }
                    SheetRule::LayerBlock { name, rules } => {
                        let layer = match name {
                            Some(name) => register_layer(&mut layers, parent, name.segments()),
                            None => {
                                let layer = layers.len();
                                layers.push(Layer::default());
                                if let Some(parent) = layers.get_mut(parent) {
                                    parent.children.push(layer);
                                }
                                layer
                            }
                        };
                        stack.push((rules.iter(), layer, at_scope, selectors));
                    }
                    SheetRule::LayerStatement(names) => {
                        for name in names {
                            register_layer(&mut layers, parent, name.segments());
                        }
                    }
                    SheetRule::Scope { start, end, rules } => {
                        let mut chain = at_scope.as_deref().cloned().unwrap_or_default();
                        chain.push(ScopeRegion {
                            start: start
                                .iter()
                                .map(|selector| selector.bind_nesting(selectors.as_ref()))
                                .collect(),
                            end: end.clone(),
                        });
                        let root = Selector::new(crate::sheet::Compound {
                            nesting: 1,
                            ..Default::default()
                        });
                        stack.push((
                            rules.iter(),
                            parent,
                            Some(std::sync::Arc::new(chain)),
                            Some(std::sync::Arc::from([root])),
                        ));
                    }
                }
            }
        }
        let mut ranks = vec![0; layers.len()];
        for root in roots.values().copied() {
            let mut rank = 0;
            let mut stack = vec![(root, false)];
            while let Some((layer, exiting)) = stack.pop() {
                if exiting {
                    if let Some(value) = ranks.get_mut(layer) {
                        *value = rank;
                    }
                    rank += 1;
                } else if let Some(value) = layers.get(layer) {
                    stack.push((layer, true));
                    stack.extend(value.children.iter().rev().map(|child| (*child, false)));
                }
            }
        }
        for rule in &mut plan.rules {
            rule.layer = ranks.get(rule.layer).copied().unwrap_or_default();
        }
        plan
    }

    pub fn matching<Element: SelectorElement>(&self, element: Element) -> MatchedDeclarations {
        self.matching_target(MatchTarget::element(element))
    }

    pub fn matching_target<Element: SelectorElement>(
        &self,
        target: MatchTarget<'_, Element>,
    ) -> MatchedDeclarations {
        let element = target.origin();
        let mut candidates = Vec::new();
        for (rule_index, planned) in self.rules.iter().enumerate() {
            if !planned.selectors.iter().any(|selector| {
                selector.pseudo_path().len() == target.pseudo_path().len()
                    && selector
                        .pseudo_path()
                        .iter()
                        .zip(target.pseudo_path())
                        .all(|(pseudo, state)| pseudo.kind == state.kind)
            }) {
                continue;
            }
            if planned.scope.is_some() && element.scope() != planned.scope {
                continue;
            }
            // A selector list acts as separate rules; the best matching selector
            // decides the block's specificity.
            let matching_specificity = |scope| {
                planned
                    .selectors
                    .iter()
                    .filter(|selector| selector.matches_target_scoped(target, scope))
                    .map(Selector::specificity)
                    .max()
            };
            let matched = match &planned.at_scope {
                Some(chain) => resolve_scopes(chain, element)
                    .into_iter()
                    .filter_map(|(scope, proximity)| {
                        matching_specificity(scope)
                            .map(|specificity| (specificity, u16::MAX.saturating_sub(proximity)))
                    })
                    .max(),
                None => matching_specificity(None).map(|specificity| (specificity, 0)),
            };
            let Some((specificity, proximity_rank)) = matched else {
                continue;
            };
            for (declaration_index, declaration) in planned.declarations.iter().enumerate() {
                candidates.push(Candidate {
                    key: (
                        planned.origin,
                        planned.layer,
                        specificity,
                        proximity_rank,
                        rule_index,
                        declaration_index,
                    ),
                    declaration,
                });
            }
        }
        candidates.sort_by_key(|candidate| candidate.key);
        MatchedDeclarations {
            declarations: candidates
                .into_iter()
                .map(|candidate| candidate.declaration.clone())
                .collect(),
            element: true,
            pseudo: !target.pseudo_path().is_empty(),
            placeholder: target
                .pseudo_path()
                .last()
                .is_some_and(|pseudo| pseudo.kind == crate::sheet::PseudoElement::Placeholder),
        }
    }
}

fn resolve_scopes<Element: SelectorElement>(
    chain: &[ScopeRegion],
    element: Element,
) -> Vec<(Option<Element>, u16)> {
    let mut document_root = element;
    while let Some(parent) = document_root.parent() {
        document_root = parent;
    }
    let mut contexts = vec![(None, u16::MAX)];
    for region in chain {
        let mut nested = Vec::new();
        for (scope, _) in contexts {
            let ceiling = scope.unwrap_or(document_root);
            let mut current = Some(element);
            let mut proximity = 0u16;
            while let Some(at) = current {
                let starts = if region.start.is_empty() {
                    at.identity() == document_root.identity()
                } else {
                    region
                        .start
                        .iter()
                        .any(|selector| selector.matches_scoped(at, scope))
                };
                if starts {
                    let mut descendant = element;
                    let mut limited = false;
                    while !region.end.is_empty() && descendant.identity() != at.identity() {
                        if region
                            .end
                            .iter()
                            .any(|selector| selector.matches_scoped(descendant, Some(at)))
                        {
                            limited = true;
                            break;
                        }
                        let Some(parent) = descendant.parent() else {
                            break;
                        };
                        descendant = parent;
                    }
                    if !limited
                        && !nested.iter().any(|(root, _): &(Option<Element>, u16)| {
                            root.is_some_and(|root| root.identity() == at.identity())
                        })
                    {
                        nested.push((Some(at), proximity));
                    }
                }
                if at.identity() == ceiling.identity() {
                    break;
                }
                current = at.parent();
                proximity = proximity.saturating_add(1);
            }
        }
        contexts = nested;
        if contexts.is_empty() {
            break;
        }
    }
    contexts
}

fn register_layer(layers: &mut Vec<Layer>, mut parent: usize, segments: &[Symbol]) -> usize {
    for segment in segments {
        let found = layers.get(parent).and_then(|layer| {
            layer.children.iter().copied().find(|child| {
                layers
                    .get(*child)
                    .is_some_and(|value| value.name == Some(*segment))
            })
        });
        parent = match found {
            Some(layer) => layer,
            None => {
                let layer = layers.len();
                layers.push(Layer {
                    name: Some(*segment),
                    children: Vec::new(),
                });
                if let Some(parent) = layers.get_mut(parent) {
                    parent.children.push(layer);
                }
                layer
            }
        };
    }
    parent
}

impl ComputedStyle {
    /// Resolve the style one element receives from matching rules. The
    /// Sheet order establishes named layers' first occurrence and source order.
    /// Origin, layer rank and specificity precede source order. Media groups gate
    /// registration and matching; a sheet's scope filters matching only.
    pub fn cascade<Element: SelectorElement>(
        sheets: &[&StyleSheet],
        element: Element,
        context: &StyleContext,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> Self {
        MatchedDeclarations::matching(sheets, element, context).resolve(variables, parent)
    }
}

/// Resolve an element and its ancestors, root first, sharing one execution plan.
pub fn cascade_tree<Element: SelectorElement>(
    sheets: &[&StyleSheet],
    element: Element,
    context: &StyleContext,
    variables: &VariableSet,
    parent: Option<&ComputedStyle>,
) -> ComputedStyle {
    let plan = CascadePlan::new(sheets, context);
    let mut resolved = parent.cloned();
    let mut ancestors: Vec<_> =
        std::iter::successors(Some(element), |element| element.parent()).collect();
    ancestors.reverse();
    for ancestor in ancestors {
        resolved = Some(
            plan.matching(ancestor)
                .resolve(variables, resolved.as_ref()),
        );
    }
    resolved.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use ui_core::Color;
    use ui_core::foundation::geom::Size;

    use super::ComputedStyle;
    use crate::matching::ElementMeta;
    use crate::media::{ColorScheme, MediaQuery, StyleContext};
    use crate::property::Declaration;
    use crate::sheet::{
        Compound, DeclarationBuilder, Origin, PseudoClass, ScopeId, Selector, StateSet, StyleSheet,
    };
    use crate::symbol::Symbol;
    use crate::variable::VariableSet;

    const RED: Color = Color::rgb(1.0, 0.0, 0.0);
    const BLUE: Color = Color::rgb(0.0, 0.0, 1.0);
    const GREEN: Color = Color::rgb(0.0, 1.0, 0.0);
    const BLACK: Color = Color::rgb(0.0, 0.0, 0.0);

    fn cascade(
        sheets: &[&StyleSheet],
        path: &[ElementMeta<'_>],
        context: &StyleContext,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> ComputedStyle {
        let parents: Vec<_> = (0..path.len()).map(|index| index.checked_sub(1)).collect();
        let tree = crate::SelectorTree::new(path, &parents).unwrap();
        ComputedStyle::cascade(
            sheets,
            tree.element(path.len() - 1).unwrap(),
            context,
            variables,
            parent,
        )
    }

    fn matches(selector: &Selector, path: &[ElementMeta<'_>]) -> bool {
        let parents: Vec<_> = (0..path.len()).map(|index| index.checked_sub(1)).collect();
        let tree = crate::SelectorTree::new(path, &parents).unwrap();
        selector.matches(tree.element(path.len() - 1).unwrap())
    }

    fn card_class() -> [Symbol; 1] {
        [Symbol::str("card")]
    }

    #[test]
    fn origin_and_specificity_pick_one_declaration() {
        let classes = card_class();
        let path = [ElementMeta {
            id: Some(Symbol::str("main-card")),
            classes: &classes,
            ..Default::default()
        }];

        // The app sheet comes first in the slice; origin still outranks it.
        let app = StyleSheet::builder(Origin::App)
            .rule(Selector::class("card"), |rules: DeclarationBuilder| {
                rules.background_color(BLUE)
            })
            .rule(Selector::id("main-card"), |rules: DeclarationBuilder| {
                rules.background_color(GREEN)
            })
            .rule(Selector::class("card"), |rules: DeclarationBuilder| {
                rules.background_color(BLACK)
            })
            .build();
        let component = StyleSheet::builder(Origin::Component)
            .rule(Selector::class("card"), |rules: DeclarationBuilder| {
                rules.background_color(RED)
            })
            .build();

        let style = cascade(
            &[&app, &component],
            &path,
            &StyleContext::default(),
            &VariableSet::new(),
            None,
        );
        // The id rule beats later class rules within the app origin.
        assert_eq!(style.background_color, Some(GREEN));

        let inline = StyleSheet::inline(vec![Declaration::BackgroundColor(BLACK.into())]);
        let style = cascade(
            &[&inline, &app, &component],
            &path,
            &StyleContext::default(),
            &VariableSet::new(),
            None,
        );
        assert_eq!(style.background_color, Some(BLACK));
    }

    #[test]
    fn a_descendant_selector_needs_an_ancestor_and_a_child_needs_the_parent() {
        let panel = [Symbol::str("panel")];
        let wrapper = [Symbol::str("wrapper")];
        let card = card_class();
        let panel = ElementMeta {
            classes: &panel,
            ..Default::default()
        };
        let wrapper = ElementMeta {
            classes: &wrapper,
            ..Default::default()
        };
        let card = ElementMeta {
            classes: &card,
            ..Default::default()
        };

        let descendant = Selector::class("panel").descendant(Compound::class("card"));
        let child = Selector::class("panel").child(Compound::class("card"));

        assert!(matches(&descendant, &[panel, wrapper, card]));
        assert!(!matches(&child, &[panel, wrapper, card]));
        assert!(matches(&child, &[panel, card]));
        assert!(!matches(&descendant, &[wrapper, card]));
    }

    #[test]
    fn a_pseudo_class_reads_the_state_set() {
        let classes = card_class();
        let plain = [ElementMeta {
            classes: &classes,
            ..Default::default()
        }];
        let hovered = [ElementMeta {
            classes: &classes,
            states: StateSet::HOVER,
            ..Default::default()
        }];
        let selector = Selector::class("card").pseudo(PseudoClass::Hover);

        assert!(!matches(&selector, &plain));
        assert!(matches(&selector, &hovered));
    }

    #[test]
    fn a_scoped_sheet_applies_only_inside_its_scope() {
        let classes = card_class();
        let inside = [ElementMeta {
            classes: &classes,
            scope: Some(ScopeId::str("panel")),
            ..Default::default()
        }];
        let outside = [ElementMeta {
            classes: &classes,
            ..Default::default()
        }];
        let sheet = StyleSheet::builder(Origin::Component)
            .scope(ScopeId::str("panel"))
            .rule(Selector::class("card"), |rules: DeclarationBuilder| {
                rules.background_color(RED)
            })
            .build();

        assert_eq!(
            cascade(
                &[&sheet],
                &inside,
                &StyleContext::default(),
                &VariableSet::new(),
                None
            )
            .background_color,
            Some(RED)
        );
        assert_eq!(
            cascade(
                &[&sheet],
                &outside,
                &StyleContext::default(),
                &VariableSet::new(),
                None
            )
            .background_color,
            None
        );
    }

    #[test]
    fn a_media_condition_reads_the_style_context() {
        let classes = card_class();
        let path = [ElementMeta {
            classes: &classes,
            ..Default::default()
        }];
        let sheet = StyleSheet::builder(Origin::App)
            .rule(Selector::class("card"), |rules: DeclarationBuilder| {
                rules.background_color(RED)
            })
            .rule_in(
                MediaQuery::color_scheme(ColorScheme::Dark),
                Selector::class("card"),
                |rules: DeclarationBuilder| rules.background_color(BLUE),
            )
            .rule_in(
                MediaQuery::min_width(600.0),
                Selector::class("card"),
                |rules: DeclarationBuilder| rules.opacity(0.5),
            )
            .build();

        let light = cascade(
            &[&sheet],
            &path,
            &StyleContext::default(),
            &VariableSet::new(),
            None,
        );
        assert_eq!(light.background_color, Some(RED));
        // No viewport is known, so the size condition does not match.
        assert_eq!(light.opacity, None);

        let dark = StyleContext {
            color_scheme: ColorScheme::Dark,
            viewport: Some(Size::new(800.0, 600.0)),
            ..Default::default()
        };
        let style = cascade(&[&sheet], &path, &dark, &VariableSet::new(), None);
        assert_eq!(style.background_color, Some(BLUE));
        assert_eq!(style.opacity, Some(0.5));
    }

    #[test]
    fn layers_register_before_matching_and_order_before_specificity() {
        let path = [ElementMeta {
            id: Some(Symbol::str("main")),
            classes: &[Symbol::str("card")],
            ..Default::default()
        }];
        let mut actual = Vec::new();
        let mut expected_colors = Vec::new();
        for (prelude, source, expected) in [
            (
                "@layer app, library;",
                "@layer library { #main { color: red; } } @layer app { .card { color: blue; } }",
                RED,
            ),
            (
                "@layer first { .absent { color: red; } } @layer second {}",
                "@layer second { .card { color: blue; } } @layer first { #main { color: red; } }",
                BLUE,
            ),
            (
                "",
                "@layer first { #main { color: red; } } @layer second { .card { color: blue; } }",
                BLUE,
            ),
            (
                "",
                "@layer parent { .card { color: #00ff00; } @layer child { #main { color: red; } } }",
                GREEN,
            ),
            (
                "",
                "@layer first.child { #main { color: red; } } @layer second { .card { color: blue; } } @layer first { .card { color: green; } }",
                BLUE,
            ),
            (
                "",
                ".card { color: blue; } @layer later { #main { color: red; } }",
                BLUE,
            ),
            (
                r"@layer a.b, a\.b;",
                r"@layer a\.b { .card { color: green; } } @layer a { @layer b { #main { color: red; } } } @layer a\.b { .card { color: blue; } }",
                BLUE,
            ),
            (
                "@layer A, a;",
                "@layer a { .card { color: blue; } } @layer A { #main { color: red; } }",
                BLUE,
            ),
        ] {
            let mut prelude = StyleSheet::parse(prelude, Origin::App).unwrap();
            prelude.scope = Some(ScopeId::str("elsewhere"));
            let sheet = StyleSheet::parse(source, Origin::App).unwrap();
            let style = cascade(
                &[&prelude, &sheet],
                &path,
                &StyleContext::default(),
                &VariableSet::new(),
                None,
            );
            actual.push(style.color);
            expected_colors.push(Some(expected));
        }

        let shared = std::sync::Arc::new(
            StyleSheet::parse(
                "@layer { .card { color: red; } } @layer named { .card { color: blue; } }",
                Origin::App,
            )
            .unwrap(),
        );
        let style = cascade(
            &[&shared, &shared],
            &path,
            &StyleContext::default(),
            &VariableSet::new(),
            None,
        );
        actual.push(style.color);
        expected_colors.push(Some(RED));
        assert_eq!(actual, expected_colors);
    }

    #[test]
    fn a_scope_applies_inside_its_root_and_stops_at_the_limit() {
        let card = [Symbol::str("card")];
        let title = [Symbol::str("title")];
        let body = [Symbol::str("body")];
        let other = [Symbol::str("other")];
        let card = ElementMeta {
            classes: &card,
            ..Default::default()
        };
        let title = ElementMeta {
            classes: &title,
            ..Default::default()
        };
        let body = ElementMeta {
            classes: &body,
            ..Default::default()
        };
        let other = ElementMeta {
            classes: &other,
            ..Default::default()
        };
        let sheet = StyleSheet::builder(Origin::App)
            .at_scope(
                [Selector::class("card")],
                [Selector::class("body")],
                |group| {
                    group.rule(Selector::class("title"), |rules: DeclarationBuilder| {
                        rules.background_color(RED)
                    })
                },
            )
            .build();
        let context = StyleContext::default();
        let variables = VariableSet::new();
        let inside = cascade(&[&sheet], &[card, title], &context, &variables, None);
        assert_eq!(inside.background_color, Some(RED));
        let outside = cascade(&[&sheet], &[other, title], &context, &variables, None);
        assert_eq!(outside.background_color, None);
        let limited = cascade(&[&sheet], &[card, body, title], &context, &variables, None);
        assert_eq!(limited.background_color, None);
    }

    #[test]
    fn scope_proximity_uses_retained_tree() {
        let outer = [Symbol::str("outer")];
        let inner = [Symbol::str("inner")];
        let leaf = [Symbol::str("leaf")];
        let outer = ElementMeta {
            classes: &outer,
            ..Default::default()
        };
        let inner = ElementMeta {
            classes: &inner,
            ..Default::default()
        };
        let leaf = ElementMeta {
            classes: &leaf,
            ..Default::default()
        };
        let near_first = StyleSheet::builder(Origin::App)
            .at_scope([Selector::class("inner")], [], |group| {
                group.rule(Selector::class("leaf"), |rules: DeclarationBuilder| {
                    rules.background_color(BLUE)
                })
            })
            .at_scope([Selector::class("outer")], [], |group| {
                group.rule(Selector::class("leaf"), |rules: DeclarationBuilder| {
                    rules.background_color(RED)
                })
            })
            .build();
        let context = StyleContext::default();
        let variables = VariableSet::new();
        let style = cascade(
            &[&near_first],
            &[outer, inner, leaf],
            &context,
            &variables,
            None,
        );
        assert_eq!(
            style.background_color,
            Some(BLUE),
            "the nearer scope wins even when the farther scope is later"
        );

        let specific = StyleSheet::builder(Origin::App)
            .at_scope([Selector::class("inner")], [], |group| {
                group.rule(Selector::class("leaf"), |rules: DeclarationBuilder| {
                    rules.background_color(BLUE)
                })
            })
            .at_scope([Selector::class("outer")], [], |group| {
                group.rule(Selector::id("leaf"), |rules: DeclarationBuilder| {
                    rules.background_color(RED)
                })
            })
            .build();
        let id = [Symbol::str("leaf")];
        let leaf_with_id = ElementMeta {
            id: Some(Symbol::str("leaf")),
            classes: &id,
            ..Default::default()
        };
        let style = cascade(
            &[&specific],
            &[outer, inner, leaf_with_id],
            &context,
            &variables,
            None,
        );
        assert_eq!(
            style.background_color,
            Some(RED),
            "specificity is decided before proximity"
        );
    }

    #[test]
    fn the_scope_pseudo_names_only_the_root() {
        let card = [Symbol::str("card")];
        let title = [Symbol::str("title")];
        let card = ElementMeta {
            classes: &card,
            ..Default::default()
        };
        let title = ElementMeta {
            classes: &title,
            ..Default::default()
        };
        let sheet = StyleSheet::builder(Origin::App)
            .at_scope([Selector::class("card")], [], |group| {
                group.rule(
                    Selector::universal().pseudo(PseudoClass::Scope),
                    |rules: DeclarationBuilder| rules.background_color(GREEN),
                )
            })
            .build();
        let context = StyleContext::default();
        let variables = VariableSet::new();
        let root = cascade(&[&sheet], &[card], &context, &variables, None);
        assert_eq!(root.background_color, Some(GREEN));
        let child = cascade(&[&sheet], &[card, title], &context, &variables, None);
        assert_eq!(child.background_color, None);
    }
}
