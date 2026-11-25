//! Origin, specificity and source order deciding which declarations apply.

use crate::computed::ComputedStyle;
use crate::matching::{ElementMeta, Specificity};
use crate::media::StyleContext;
use crate::property::Declaration;
use crate::sheet::{Origin, StyleSheet};
use crate::variable::VariableSet;

/// One matching declaration with everything the cascade orders it by, lowest first.
struct Candidate<'a> {
    key: (Origin, Specificity, usize, usize, usize),
    declaration: &'a Declaration,
}

impl ComputedStyle {
    /// Resolve the style the element at the end of `path` receives from matching rules.
    ///
    /// `path` is the ancestry, root first, ending with the element being styled. The
    /// sheets may arrive in any order within an origin: origin, specificity, then
    /// source order decides, and an element outside a scoped sheet's scope is not
    /// matched. A rule's media condition is checked against `context`, and inline
    /// style enters as [`StyleSheet::inline`].
    pub fn cascade(
        sheets: &[&StyleSheet],
        path: &[ElementMeta<'_>],
        context: &StyleContext,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> Self {
        let Some(element) = path.last() else {
            return Self::default();
        };
        let mut candidates = Vec::new();
        for (sheet_index, sheet) in sheets.iter().enumerate() {
            if let Some(scope) = sheet.scope
                && element.scope != Some(scope)
            {
                continue;
            }
            for (rule_index, rule) in sheet.rules.iter().enumerate() {
                if let Some(condition) = &rule.condition
                    && !condition.matches(context)
                {
                    continue;
                }
                // A selector list acts as separate rules; the best matching selector
                // decides the block's specificity.
                let Some(specificity) = rule
                    .selectors
                    .iter()
                    .filter(|selector| selector.matches(path))
                    .map(|selector| selector.specificity())
                    .max()
                else {
                    continue;
                };
                for (declaration_index, declaration) in rule.declarations.iter().enumerate() {
                    candidates.push(Candidate {
                        key: (
                            sheet.origin,
                            specificity,
                            sheet_index,
                            rule_index,
                            declaration_index,
                        ),
                        declaration,
                    });
                }
            }
        }
        candidates.sort_by_key(|candidate| candidate.key);

        let mut style = Self::default();
        for candidate in candidates {
            candidate
                .declaration
                .resolve_into(&mut style, variables, parent);
        }
        style.inherit_missing_from(parent);
        style
    }
}

/// Resolve each prefix of `path` in turn, feeding one prefix's result into the next.
///
/// This is what makes an inherited property travel down the element ancestry; an
/// element lane builds that path from `Env` layers, a template lane from the tree.
pub fn cascade_path(
    sheets: &[&StyleSheet],
    path: &[ElementMeta<'_>],
    context: &StyleContext,
    variables: &VariableSet,
    parent: Option<&ComputedStyle>,
) -> ComputedStyle {
    let mut resolved = parent.cloned();
    for end in 1..=path.len() {
        resolved = Some(ComputedStyle::cascade(
            sheets,
            &path[..end],
            context,
            variables,
            resolved.as_ref(),
        ));
    }
    resolved.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use ui_core::Color;
    use ui_core::geom::Size;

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

        let style = ComputedStyle::cascade(
            &[&app, &component],
            &path,
            &StyleContext::default(),
            &VariableSet::new(),
            None,
        );
        // The id rule beats later class rules within the app origin.
        assert_eq!(style.background_color, Some(GREEN));

        let inline = StyleSheet::inline(vec![Declaration::BackgroundColor(BLACK.into())]);
        let style = ComputedStyle::cascade(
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

        assert!(descendant.matches(&[panel, wrapper, card]));
        assert!(!child.matches(&[panel, wrapper, card]));
        assert!(child.matches(&[panel, card]));
        assert!(!descendant.matches(&[wrapper, card]));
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

        assert!(!selector.matches(&plain));
        assert!(selector.matches(&hovered));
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
            ComputedStyle::cascade(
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
            ComputedStyle::cascade(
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

        let light = ComputedStyle::cascade(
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
        let style = ComputedStyle::cascade(&[&sheet], &path, &dark, &VariableSet::new(), None);
        assert_eq!(style.background_color, Some(BLUE));
        assert_eq!(style.opacity, Some(0.5));
    }
}
