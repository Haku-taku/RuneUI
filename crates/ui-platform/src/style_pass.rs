//! The application API's style pass.
//!
//! The retained tree is the styling tree. This resolver adapts its read-only cursor,
//! reads the sheets and variables installed through `Env`, runs
//! the CSS cascade and lowers the result into [`StyleSink`]. `ui-core` only calls the
//! neutral [`StyleResolver`]; it never learns a selector.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::rc::Weak;
use std::sync::Arc;

use ui_core::SignalStamp;
use ui_core::env::{Env, Props};
use ui_core::style::{
    SelectorDependencies, SelectorReads, StyleElement, StyleInput, StyleResolver, StyleSink,
};
use ui_css::{
    ColorScheme, ComputedStyle, InlineStyle, MatchedDeclarations, ScopeId, SelectorElement, Sheet,
    StyleEnv, StyleSheet, Symbol, VariableSet,
};

const MAX_MATCH_CACHE: usize = 4096;

/// Element-owned CSS declarations on the element declaration.
pub trait CssViewExt: ui_core::tree::attributes::Styled {
    fn css(self, style: InlineStyle) -> Self {
        self.style_input(style)
    }

    fn css_signal(self, style: ui_core::Signal<InlineStyle>) -> Self {
        self.style_signal(style)
    }
}

impl<Builder: ui_core::tree::attributes::Styled> CssViewExt for Builder {}

#[derive(Clone, PartialEq, Eq, Hash)]
struct MatchKey {
    plan: PlanKey,
    element: ui_core::NodeId,
    pseudo_path: Vec<ui_css::PseudoState>,
}

#[derive(Clone, Copy)]
struct CssElement<'a>(StyleElement<'a>);

impl SelectorElement for CssElement<'_> {
    type Identity = ui_core::NodeId;

    fn identity(self) -> Self::Identity {
        self.0.id()
    }
    fn parent(self) -> Option<Self> {
        self.0.parent().map(Self)
    }
    fn previous_sibling(self) -> Option<Self> {
        self.0.previous_sibling().map(Self)
    }
    fn next_sibling(self) -> Option<Self> {
        self.0.next_sibling().map(Self)
    }
    fn first_child(self) -> Option<Self> {
        self.0.first_child().map(Self)
    }
    fn has_type(self, _name: Symbol) -> bool {
        false
    }
    fn has_role(self, role: Symbol) -> bool {
        self.0
            .role()
            .is_some_and(|value| Symbol::of(value.name()) == role)
    }
    fn has_id(self, id: Symbol) -> bool {
        self.0
            .node_id()
            .is_some_and(|value| Symbol::from_u64(value.as_u64()) == id)
    }
    fn has_class(self, class: Symbol) -> bool {
        self.0
            .has_class(ui_core::view::Class::from_u64(class.as_u64()))
    }
    fn has_state(self, state: ui_css::StateSet) -> bool {
        self.0.has_state(state)
    }
    fn scope(self) -> Option<ScopeId> {
        None
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct PlanKey {
    sheets: Vec<usize>,
    color_scheme: ColorScheme,
    reduced_motion: bool,
    viewport: [u32; 2],
}

struct CachedStyle {
    formatting: ui_core::style::FormattingContext,
    authored: ui_core::style::AuthoredStyle,
    inline: InlineStyle,
    parent: Option<Weak<dyn Any>>,
    variables: VariableSet,
    resolved: Weak<dyn Any>,
}

impl CachedStyle {
    fn matches(
        &self,
        parent: Option<&Rc<dyn Any>>,
        variables: &VariableSet,
        inline: &InlineStyle,
        authored: &ui_core::style::AuthoredStyle,
        formatting: ui_core::style::FormattingContext,
    ) -> bool {
        if self.variables != *variables
            || self.inline != *inline
            || self.authored != *authored
            || self.formatting != formatting
        {
            return false;
        }
        match (&self.parent, parent) {
            (None, None) => true,
            (Some(stored), Some(current)) => stored
                .upgrade()
                .is_some_and(|stored| Rc::ptr_eq(&stored, current)),
            _ => false,
        }
    }
}

struct MatchEntry {
    dependencies: SelectorDependencies,
    declarations: MatchedDeclarations,
    last: Option<CachedStyle>,
}

/// The CSS resolver installed on the template lane.
pub struct CssStyleResolver {
    plans: RefCell<HashMap<PlanKey, (Vec<Sheet>, Rc<ui_css::__private::CascadePlan>)>>,
    matches: RefCell<HashMap<MatchKey, Vec<MatchEntry>>>,
    #[cfg(test)]
    match_count: std::cell::Cell<usize>,
}

impl CssStyleResolver {
    pub fn new() -> Self {
        Self {
            plans: RefCell::new(HashMap::new()),
            matches: RefCell::new(HashMap::new()),
            #[cfg(test)]
            match_count: std::cell::Cell::new(0),
        }
    }

    fn matching<'cache>(
        &self,
        cache: &'cache mut HashMap<MatchKey, Vec<MatchEntry>>,
        plan_key: PlanKey,
        plan: &ui_css::__private::CascadePlan,
        target: ui_css::MatchTarget<'_, CssElement<'_>>,
    ) -> Option<&'cache mut MatchEntry> {
        let key = MatchKey {
            plan: plan_key,
            element: target.origin().0.id(),
            pseudo_path: target.pseudo_path().to_vec(),
        };
        let entries = cache.entry(key).or_default();
        let position = entries
            .iter()
            .position(|entry| entry.dependencies.is_valid(target.origin().0));
        if let Some(position) = position {
            entries.swap(0, position);
        } else {
            let reads = SelectorReads::default();
            let declarations = plan.matching_target(ui_css::MatchTarget::new(
                CssElement(target.origin().0.with_reads(&reads)),
                target.pseudo_path(),
            ));
            if entries.len() >= 8 {
                entries.pop();
            }
            entries.insert(
                0,
                MatchEntry {
                    dependencies: reads.finish(),
                    declarations,
                    last: None,
                },
            );
            #[cfg(test)]
            self.match_count
                .set(self.match_count.get().saturating_add(1));
        }
        let entry = entries.first_mut()?;
        target.origin().0.record_dependencies(&entry.dependencies);
        Some(entry)
    }
}

impl Default for CssStyleResolver {
    fn default() -> Self {
        Self::new()
    }
}

/// A root style layer: the app sheet and the resolved appearance a window starts with.
pub fn root_style_env(parent: Option<Arc<Env>>, stylesheet: Option<&StyleEnv>) -> Arc<Env> {
    let mut props = Props::new();
    if let Some(stylesheet) = stylesheet {
        props.set(stylesheet.clone());
    }
    Env::with_props(parent, (), props)
}

fn theme_preference(
    env: Option<&Env>,
    reads: &mut Vec<SignalStamp>,
) -> Option<ui_core::view::ThemePreference> {
    let mut cursor = env;
    while let Some(layer) = cursor {
        let preference = if let Some(signal) =
            layer.own_property::<ui_core::Signal<ui_core::view::ThemePreference>>()
        {
            reads.push(signal.stamp());
            Some(signal.peek())
        } else {
            layer
                .own_property::<ui_core::view::ThemePreference>()
                .copied()
        };
        if let Some(preference) = preference
            && preference != ui_core::view::ThemePreference::System
        {
            return Some(preference);
        }
        cursor = layer.parent().map(|parent| parent.as_ref());
    }
    None
}

fn color_scheme(env: Option<&Env>, reads: &mut Vec<SignalStamp>) -> ColorScheme {
    match theme_preference(env, reads) {
        Some(ui_core::view::ThemePreference::Dark) => ColorScheme::Dark,
        Some(ui_core::view::ThemePreference::Light) => ColorScheme::Light,
        _ => ColorScheme::Light,
    }
}

pub(crate) fn motion_preference(env: Option<&Env>) -> Option<ui_core::view::MotionPreference> {
    motion_preference_read(env, &mut Vec::new())
}

fn motion_preference_read(
    env: Option<&Env>,
    reads: &mut Vec<SignalStamp>,
) -> Option<ui_core::view::MotionPreference> {
    let mut cursor = env;
    while let Some(layer) = cursor {
        let preference = if let Some(signal) =
            layer.own_property::<ui_core::Signal<ui_core::view::MotionPreference>>()
        {
            reads.push(signal.stamp());
            Some(signal.peek())
        } else {
            layer
                .own_property::<ui_core::view::MotionPreference>()
                .copied()
        };
        if let Some(preference) = preference
            && preference != ui_core::view::MotionPreference::System
        {
            return Some(preference);
        }
        cursor = layer.parent().map(|parent| parent.as_ref());
    }
    None
}

fn reduced_motion(env: Option<&Env>, reads: &mut Vec<SignalStamp>) -> bool {
    motion_preference_read(env, reads)
        .is_some_and(|motion| matches!(motion, ui_core::view::MotionPreference::Reduced))
}

fn variables_from_env(env: Option<&Env>) -> Option<VariableSet> {
    env.and_then(|env| env.own_property::<ui_style::Style>())
        .map(VariableSet::from_style)
}

impl StyleResolver for CssStyleResolver {
    fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn Any> {
        let inline = input
            .inputs
            .read::<InlineStyle>(input.input_reads)
            .unwrap_or_default();
        let reads = input.reads;
        let parent_style = input
            .parent
            .and_then(|value| value.downcast_ref::<ComputedStyle>());
        let mut sheet_sources: Vec<Sheet> = Vec::new();
        let mut style_variables: Vec<VariableSet> = Vec::new();
        let mut context = ui_css::StyleContext {
            color_scheme: ColorScheme::Light,
            reduced_motion: false,
            viewport: Some(input.viewport),
        };
        if let Some(env) = input.env.map(|env| env.as_ref()) {
            let mut layers = Vec::new();
            let mut cursor = Some(env);
            while let Some(layer) = cursor {
                layers.push(layer);
                cursor = layer.parent().map(|parent| parent.as_ref());
            }
            for layer in layers.into_iter().rev() {
                if let Some(styles) = layer.own_property::<StyleEnv>() {
                    sheet_sources.extend(styles.sheets().iter().cloned());
                    if !styles.variable_set().is_empty() {
                        style_variables.push(styles.variable_set().clone());
                    }
                } else if let Some(signal) = layer.own_property::<ui_core::Signal<StyleEnv>>() {
                    // A sheet provider: the value is read live, so a write re-resolves
                    // without re-running the scope that installed the provider.
                    reads.push(signal.stamp());
                    signal.peek_with(|styles| {
                        sheet_sources.extend(styles.sheets().iter().cloned());
                        if !styles.variable_set().is_empty() {
                            style_variables.push(styles.variable_set().clone());
                        }
                    });
                }
                if let Some(variables) = variables_from_env(Some(layer)) {
                    style_variables.push(variables);
                }
            }
            context.color_scheme = color_scheme(Some(env), &mut *reads);
            context.reduced_motion = reduced_motion(Some(env), &mut *reads);
        }
        let sheets: Vec<&StyleSheet> = sheet_sources.iter().map(Sheet::as_sheet).collect();
        let sheet_ids: Vec<usize> = sheets
            .iter()
            .map(|sheet| *sheet as *const StyleSheet as *const () as usize)
            .collect();
        let plan_key = PlanKey {
            sheets: sheet_ids,
            color_scheme: context.color_scheme,
            reduced_motion: context.reduced_motion,
            viewport: [input.viewport.w.to_bits(), input.viewport.h.to_bits()],
        };
        let mut variables = VariableSet::new();
        for lower in style_variables.into_iter().rev() {
            variables.merge_under(&lower);
        }
        let mut cache = self.matches.borrow_mut();
        if cache.len() >= MAX_MATCH_CACHE {
            cache.clear();
        }
        let mut plans = self.plans.borrow_mut();
        if plans.len() >= MAX_MATCH_CACHE {
            cache.clear();
            plans.clear();
        }
        let (_, plan) = plans.entry(plan_key.clone()).or_insert_with(|| {
            (
                sheet_sources.clone(),
                Rc::new(ui_css::__private::CascadePlan::new(&sheets, &context)),
            )
        });
        let result = (|| -> Rc<dyn Any> {
            let Some(entry) = self.matching(
                &mut cache,
                plan_key.clone(),
                plan,
                ui_css::MatchTarget::element(CssElement(input.element)),
            ) else {
                return Rc::new(ComputedStyle::default());
            };
            if let Some(cached) = entry.last.as_ref().filter(|cached| {
                cached.matches(
                    input.parent,
                    &variables,
                    &inline,
                    input.authored,
                    input.formatting,
                )
            }) && let Some(resolved) = cached.resolved.upgrade()
            {
                if let Some(style) = resolved.downcast_ref::<ComputedStyle>() {
                    style.lower_into_sink_for(input.needs, sink);
                }
                return resolved;
            }
            // The parent is the nearest ancestor's resolved style from this pass, so one
            // cascade produces the element's own style and inheritance is the parent argument.
            let resolved = entry.declarations.resolve_with_context(
                &inline,
                &variables,
                parent_style,
                input.authored,
                input.formatting,
            );
            resolved.lower_into_sink_for(input.needs, sink);
            let result: Rc<dyn Any> = match input.parent {
                // An element whose computed style equals its parent's shares the parent's
                // snapshot, so a uniform subtree stays on one allocation and its descendants
                // can reuse their records.
                Some(parent) if parent_style == Some(&resolved) => Rc::clone(parent),
                _ => Rc::new(resolved),
            };
            entry.last = Some(CachedStyle {
                formatting: input.formatting,
                authored: input.authored.clone(),
                inline: inline.clone(),
                parent: input.parent.map(Rc::downgrade),
                variables: variables.clone(),
                resolved: Rc::downgrade(&result),
            });
            result
        })();
        for part in input.parts {
            if part.id != ui_core::content::PLACEHOLDER {
                continue;
            }
            let path = [ui_css::PseudoState {
                kind: ui_css::PseudoElement::Placeholder,
                states: ui_core::view::StateSet::NONE,
            }];
            let Some(entry) = self.matching(
                &mut cache,
                plan_key.clone(),
                plan,
                ui_css::MatchTarget::new(CssElement(input.element), &path),
            ) else {
                continue;
            };
            let resolved = entry.declarations.resolve_with_context(
                &InlineStyle::default(),
                &variables,
                result.downcast_ref::<ComputedStyle>(),
                &Default::default(),
                Default::default(),
            );
            let mut lowered = StyleSink::default();
            resolved.lower_into_sink_for(part.needs, &mut lowered);
            let mut style = lowered.content_style();
            style.text.decoration = Some(resolved.text_decoration_effective.clone());
            style.text.line_height = None;
            style.text.align = None;
            style.text.indent = None;
            style.text.line_limit = None;
            sink.content_part(part.id, style);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_core::Color;
    use ui_core::foundation::geom::Size;
    use ui_core::style::{StyleNeeds, StyleTree, StyleTreeNode};
    use ui_core::view::{Class, StateSet, StyleFacts};

    #[test]
    fn system_preferences_fall_back_by_layer_and_fixed_overrides_shadow_signals() {
        use ui_core::view::{MotionPreference, ThemePreference};
        let signals = ui_core::SignalStore::shared();
        let theme = ui_core::Signal::new(&signals, ui_core::Id::str("host-theme"), || {
            ThemePreference::Dark
        });
        let motion = ui_core::Signal::new(&signals, ui_core::Id::str("host-motion"), || {
            MotionPreference::Reduced
        });
        let local_theme = ui_core::Signal::new(&signals, ui_core::Id::str("local-theme"), || {
            ThemePreference::System
        });
        let local_motion = ui_core::Signal::new(&signals, ui_core::Id::str("local-motion"), || {
            MotionPreference::System
        });
        let mut host = Props::new();
        host.set(theme.clone()).set(motion.clone());
        let host = Env::with_props(None, (), host);
        let mut local = Props::new();
        local.set(local_theme.clone()).set(local_motion.clone());
        let local = Env::with_props(Some(host), (), local);
        let mut reads = Vec::new();
        assert_eq!(color_scheme(Some(&local), &mut reads), ColorScheme::Dark);
        assert!(reduced_motion(Some(&local), &mut reads));
        theme.set(ThemePreference::Light);
        motion.set(MotionPreference::Full);
        assert!(reads.iter().any(SignalStamp::changed));
        assert_eq!(
            color_scheme(Some(&local), &mut Vec::new()),
            ColorScheme::Light
        );
        assert!(!reduced_motion(Some(&local), &mut Vec::new()));

        local_theme.set(ThemePreference::Dark);
        local_motion.set(MotionPreference::Reduced);
        assert_eq!(
            color_scheme(Some(&local), &mut Vec::new()),
            ColorScheme::Dark
        );
        assert!(reduced_motion(Some(&local), &mut Vec::new()));
        let mut fixed = Props::new();
        fixed
            .set(ThemePreference::Light)
            .set(MotionPreference::Full);
        let fixed = Env::with_props(Some(local), (), fixed);
        let mut reads = Vec::new();
        assert_eq!(color_scheme(Some(&fixed), &mut reads), ColorScheme::Light);
        assert!(!reduced_motion(Some(&fixed), &mut reads));
        assert!(
            reads.is_empty(),
            "fixed overrides must not subscribe to shadowed signals"
        );
    }

    #[derive(Clone)]
    struct StyleNode {
        facts: StyleFacts,
        state: StateSet,
    }

    fn fixture(facts: &StyleFacts, state: StateSet, ancestry: &[StyleNode]) -> StyleTree {
        let mut nodes: Vec<_> = ancestry.iter().cloned().collect();
        nodes.push(StyleNode {
            facts: facts.clone(),
            state,
        });
        let length = nodes.len();
        StyleTree::new(nodes.into_iter().enumerate().map(|(index, node)| {
            StyleTreeNode {
                id: ui_core::NodeId::from_raw(u32::try_from(index).unwrap(), 0),
                parent: index
                    .checked_sub(1)
                    .map(|parent| ui_core::NodeId::from_raw(u32::try_from(parent).unwrap(), 0)),
                children: (index + 1 < length)
                    .then(|| ui_core::NodeId::from_raw(u32::try_from(index + 1).unwrap(), 0))
                    .into_iter()
                    .collect(),
                facts: node.facts,
                state: node.state,
            }
        }))
    }

    fn fixture_element<'a>(
        tree: &'a StyleTree,
        depth: usize,
        reads: &'a SelectorReads,
    ) -> StyleElement<'a> {
        tree.element(
            ui_core::NodeId::from_raw(u32::try_from(depth).unwrap(), 0),
            reads,
        )
        .unwrap()
    }

    fn facts(class: Option<Class>) -> StyleFacts {
        StyleFacts {
            classes: class.into_iter().collect(),
            ..StyleFacts::default()
        }
    }

    fn style(css: &str) -> StyleEnv {
        StyleEnv::parse(css).expect("the test sheet is in the subset")
    }

    fn ancestor(facts: StyleFacts) -> StyleNode {
        StyleNode {
            facts,
            state: StateSet::NONE,
        }
    }

    fn resolve(
        resolver: &CssStyleResolver,
        env: &Arc<Env>,
        facts: &StyleFacts,
        state: StateSet,
        ancestry: &[StyleNode],
        parent: Option<&Rc<dyn Any>>,
        sink: &mut StyleSink,
    ) -> Rc<dyn Any> {
        let mut reads = Vec::new();
        resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(facts, state, ancestry),
                    ancestry.len(),
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(env),
                reads: &mut reads,
                viewport: Size::new(800.0, 600.0),
                parent,
                needs: StyleNeeds::ALL,
            },
            sink,
        )
    }

    #[test]
    fn sibling_dependencies_follow_live_facts_order_and_frozen_exit_relations() {
        use ui_core::reactive::anim::AnimStore;
        use ui_core::reactive::signal::SignalStore;
        use ui_core::tree::element::div;
        use ui_core::tree::reconcile::Reconciler;
        use ui_core::view::{TransitionClasses, View};
        use ui_core::{Cx, Keyed, NodeElement, ParentElement, Styled};

        struct Observed {
            css: Rc<CssStyleResolver>,
            styles: Rc<RefCell<HashMap<ui_core::NodeId, ComputedStyle>>>,
        }
        impl StyleResolver for Observed {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn Any> {
                let id = input.element.id();
                let result = self.css.style(input, sink);
                self.styles
                    .borrow_mut()
                    .insert(id, result.downcast_ref::<ComputedStyle>().unwrap().clone());
                result
            }
        }

        let signals = SignalStore::shared();
        let checked = ui_core::Signal::new(&signals, ui_core::Id::str("sibling-checked"), || false);
        let resolver = Rc::new(CssStyleResolver::new());
        let styles = Rc::new(RefCell::new(HashMap::new()));
        let env = root_style_env(
            None,
            Some(&style(
                ".trigger:checked ~ .target { background-color: red; } \
             .target { .trigger + & { opacity: 0.8; } } \
             .trigger ~ .target.item-leave-from { opacity: 0.2; } \
             .trigger ~ .target.item-leave-to { opacity: 0; transition: opacity 1s linear; } \
             .host:has(.trigger:checked) { min-width: 12px; } \
             .target:has(~ .trigger:checked) { min-height: 13px; }",
            )),
        );
        let mut animations = AnimStore::new();
        let mut cx = Cx::new(&mut animations, 0, 800, 600, 0.0, 0.0, 1.0, None);
        cx.attach_signals(signals);
        cx.attach_style_resolver(
            Some(Rc::new(Observed {
                css: resolver.clone(),
                styles: styles.clone(),
            })),
            Some(env),
        );
        let build = |order: &[u32], trigger: bool| {
            let mut root = div().class("host");
            for key in order {
                let element = match key {
                    1 => {
                        let element = div().key(*key).checked_signal(checked.clone());
                        if trigger {
                            element.class("trigger")
                        } else {
                            element
                        }
                    }
                    2 => div()
                        .key(*key)
                        .class("target")
                        .transition_classes(TransitionClasses::named("item")),
                    _ => div().key(*key),
                };
                root = root.child(element);
            }
            View::from(root)
        };
        let mut tree = Reconciler::new();
        tree.render(build(&[1, 2, 3], false), &mut cx);
        let root = tree.root().unwrap();
        let target = tree.node(root).unwrap().children[1];
        let computed = || {
            let styles = styles.borrow();
            let style = styles.get(&target).unwrap();
            (style.background_color, style.opacity)
        };
        let relational = || {
            let styles = styles.borrow();
            (
                styles.get(&root).unwrap().min_width.clone(),
                styles.get(&target).unwrap().min_height.clone(),
            )
        };
        assert_eq!(computed(), (None, None));
        assert_eq!(relational(), (None, None));
        tree.render(build(&[1, 2, 3], true), &mut cx);
        assert_eq!(computed(), (None, Some(0.8)));
        checked.set(true);
        tree.restyle(&mut cx);
        assert_eq!(computed(), (Some(Color::rgb(1.0, 0.0, 0.0)), Some(0.8)));
        assert_eq!(relational(), (Some(ui_core::layout::Len::Px(12.0)), None));
        checked.set(false);
        tree.restyle(&mut cx);
        assert_eq!(computed(), (None, Some(0.8)));
        assert_eq!(relational(), (None, None));
        checked.set(true);
        tree.restyle(&mut cx);
        assert_eq!(computed(), (Some(Color::rgb(1.0, 0.0, 0.0)), Some(0.8)));
        tree.render(build(&[2, 3], true), &mut cx);
        assert_eq!(computed(), (None, None));
        assert_eq!(relational(), (None, None));
        tree.render(build(&[1, 2, 3], true), &mut cx);
        assert_eq!(computed(), (Some(Color::rgb(1.0, 0.0, 0.0)), Some(0.8)));
        tree.render(build(&[1, 3, 2], true), &mut cx);
        assert_eq!(computed(), (Some(Color::rgb(1.0, 0.0, 0.0)), None));
        tree.render(build(&[2, 1, 3], true), &mut cx);
        assert_eq!(computed(), (None, None));
        assert_eq!(
            relational(),
            (
                Some(ui_core::layout::Len::Px(12.0)),
                Some(ui_core::layout::Len::Px(13.0))
            )
        );
        let count = resolver.match_count.get();
        tree.restyle(&mut cx);
        assert_eq!(resolver.match_count.get(), count);
        tree.render(build(&[3, 1, 2], true), &mut cx);
        assert_eq!(computed(), (Some(Color::rgb(1.0, 0.0, 0.0)), Some(0.8)));
        tree.render(build(&[1, 3], true), &mut cx);
        assert_eq!(computed().1, Some(0.2));
        tree.render(build(&[3], false), &mut cx);
        assert_eq!(computed().1, Some(0.2));
        let count = resolver.match_count.get();
        tree.restyle(&mut cx);
        assert_eq!(resolver.match_count.get(), count);
        drop(cx);
        let mut cx = Cx::new(&mut animations, 0, 800, 600, 0.1, 0.0, 1.0, None);
        cx.attach_style_resolver(
            Some(Rc::new(Observed {
                css: resolver.clone(),
                styles: styles.clone(),
            })),
            None,
        );
        tree.advance_paint(&mut cx);
        drop(cx);
        let mut cx = Cx::new(&mut animations, 0, 800, 600, 0.2, 0.0, 1.0, None);
        cx.attach_style_resolver(
            Some(Rc::new(Observed {
                css: resolver,
                styles: styles.clone(),
            })),
            None,
        );
        tree.advance_paint(&mut cx);
        assert_eq!(computed().1, Some(0.0));
    }

    #[test]
    fn authored_inputs_recascade_without_rematching_and_preserve_origin_values() {
        use ui_core::style::{AuthoredStyle, TextStyleValues};
        use ui_core::text::Family;
        let env = root_style_env(
            None,
            Some(&style(
                ".root { font-size: 9px; color: black; width: 2em; text-decoration: underline; }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let root_facts = facts(Some(Class::str("root")));
        let family = Family::Named("Origin Test Family");
        let resolve_authored = |authored: &AuthoredStyle| {
            resolver.style(
                StyleInput {
                    parts: &[],
                    formatting: Default::default(),
                    authored,
                    inputs: &Default::default(),
                    input_reads: &mut Vec::new(),
                    element: fixture_element(
                        &fixture(&root_facts, StateSet::NONE, &[]),
                        0,
                        &SelectorReads::default(),
                    ),
                    env: Some(&env),
                    reads: &mut Vec::new(),
                    viewport: Size::new(800.0, 600.0),
                    parent: None,
                    needs: StyleNeeds::ALL,
                },
                &mut StyleSink::default(),
            )
        };
        let mut authored = AuthoredStyle {
            text: TextStyleValues {
                size: Some(20.0),
                family: Some(family),
                ..Default::default()
            },
            color: Some(Color::WHITE),
            ..Default::default()
        };
        let first = resolve_authored(&authored);
        assert_eq!(
            first
                .downcast_ref::<ComputedStyle>()
                .expect("style")
                .font_size,
            Some(20.0)
        );
        let repeated = resolve_authored(&authored);
        assert!(Rc::ptr_eq(&first, &repeated));
        authored.text.size = Some(30.0);
        authored.color = Some(Color::rgb(1.0, 0.0, 0.0));
        let changed = resolve_authored(&authored);
        let computed = changed.downcast_ref::<ComputedStyle>().expect("style");
        assert_eq!(computed.font_size, Some(30.0));
        assert_eq!(computed.font_family, Some(family));
        assert_eq!(
            computed.width,
            Some(ui_css::SizeValue::Length(ui_core::layout::Len::Px(60.0)))
        );
        let origin = &computed.text_decoration_effective[0];
        assert_eq!(origin.font.size, 30.0);
        assert_eq!(origin.font.family, family);
        assert_eq!(origin.color, authored.color.unwrap());
        let restored = resolve_authored(&AuthoredStyle::default());
        assert_eq!(
            restored
                .downcast_ref::<ComputedStyle>()
                .expect("style")
                .font_size,
            Some(9.0)
        );
        assert_eq!(resolver.match_count.get(), 1);

        let child_facts = facts(None);
        let ancestry = [ancestor(root_facts.clone())];
        let mut previous = None;
        for atomic_inline in [false, true, true, false] {
            let mut sink = StyleSink::default();
            let result = resolver.style(
                StyleInput {
                    parts: &[],
                    formatting: ui_core::style::FormattingContext { atomic_inline },
                    authored: &Default::default(),
                    inputs: &Default::default(),
                    input_reads: &mut Vec::new(),
                    element: fixture_element(
                        &fixture(&child_facts, StateSet::NONE, &ancestry),
                        ancestry.len(),
                        &SelectorReads::default(),
                    ),
                    env: Some(&env),
                    reads: &mut Vec::new(),
                    viewport: Size::new(800.0, 600.0),
                    parent: Some(&first),
                    needs: StyleNeeds::ALL,
                },
                &mut sink,
            );
            let computed = result.downcast_ref::<ComputedStyle>().expect("child");
            assert_eq!(computed.font_size, Some(20.0));
            assert_eq!(computed.color, Some(Color::WHITE));
            assert_eq!(
                computed.text_decoration_effective.len(),
                usize::from(!atomic_inline)
            );
            if let Some((was_atomic, previous)) = &previous {
                assert_eq!(Rc::ptr_eq(previous, &result), *was_atomic == atomic_inline);
            }
            previous = Some((atomic_inline, result));
        }
        assert_eq!(resolver.match_count.get(), 2);
    }

    #[test]
    fn a_hover_no_rule_names_reuses_the_matched_declarations() {
        let env = root_style_env(
            None,
            Some(&style(
                ".root { color: #ff0000; } .root:hover::before { color: #00ff00; } @scope (.root:hover) { :scope::before { color: green; } }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let root_facts = facts(Some(Class::str("root")));
        let first = resolve(
            &resolver,
            &env,
            &root_facts,
            StateSet::NONE,
            &[],
            None,
            &mut StyleSink::default(),
        );
        let second = resolve(
            &resolver,
            &env,
            &root_facts,
            StateSet::HOVER,
            &[],
            None,
            &mut StyleSink::default(),
        );

        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(
            resolver.match_count.get(),
            1,
            "a state no selector names does not enter the match key"
        );
    }

    #[test]
    fn a_compiled_sheet_reaches_the_cascade_without_text() {
        let sheet = ui_css_macro::css!(".root { color: #ff0000; }");
        let env = root_style_env(None, Some(&StyleEnv::from(sheet)));
        let resolver = CssStyleResolver::new();
        let root = facts(Some(Class::str("root")));
        let resolved = resolve(
            &resolver,
            &env,
            &root,
            StateSet::NONE,
            &[],
            None,
            &mut StyleSink::default(),
        );

        assert_eq!(
            resolved
                .downcast_ref::<ComputedStyle>()
                .and_then(|style| style.color),
            Some(Color::rgb(1.0, 0.0, 0.0)),
            "the compiled sheet is the only source, and it resolves"
        );
    }

    #[test]
    fn a_subject_hover_rule_rematches_the_element_it_names() {
        let env = root_style_env(
            None,
            Some(&style(
                "@layer components { @media (min-width: 600px) { \
                 .root, .root::before { &:not(:where(:hover)) { color: #ff0000; } :is(&:hover) { color: #0000ff; } } } } \
                 .root:hover::before { color: #00ff00; }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let root_facts = facts(Some(Class::str("root")));
        let mut sink = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &root_facts,
            StateSet::NONE,
            &[],
            None,
            &mut sink,
        );
        let mut hovered = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &root_facts,
            StateSet::HOVER,
            &[],
            None,
            &mut hovered,
        );

        let mut expected = StyleSink::default();
        expected.ink(Color::from_rgba8(255, 0, 0, 255));
        assert_eq!(sink, expected);
        let mut expected = StyleSink::default();
        expected.ink(Color::from_rgba8(0, 0, 255, 255));
        assert_eq!(hovered, expected);
        assert_eq!(resolver.match_count.get(), 2);

        let sheet = StyleSheet::parse(".root { color: red; } .root:hover::before { color: blue; } .root::before:hover { opacity: 0.5; } .root::after { color: green; }", ui_css::Origin::App).unwrap();
        let reads = SelectorReads::default();
        let initial = fixture(&root_facts, StateSet::NONE, &[]);
        let pseudo = [ui_css::PseudoState {
            kind: ui_css::PseudoElement::Before,
            states: StateSet::NONE,
        }];
        let key = PlanKey {
            sheets: vec![&sheet as *const StyleSheet as usize],
            color_scheme: ColorScheme::Light,
            reduced_motion: false,
            viewport: [0; 2],
        };
        let plan = ui_css::__private::CascadePlan::new(&[&sheet], &Default::default());
        let resolver = CssStyleResolver::new();
        let mut cache = HashMap::new();
        let initial_target = CssElement(fixture_element(&initial, 0, &reads));
        let plain = resolver
            .matching(
                &mut cache,
                key.clone(),
                &plan,
                ui_css::MatchTarget::element(initial_target),
            )
            .unwrap()
            .declarations
            .clone();
        assert_eq!(
            plain.resolve(&VariableSet::default(), None).color,
            Some(Color::rgb(1.0, 0.0, 0.0))
        );
        let matched = resolver
            .matching(
                &mut cache,
                key.clone(),
                &plan,
                ui_css::MatchTarget::new(initial_target, &pseudo),
            )
            .unwrap();
        assert_eq!(
            matched
                .declarations
                .resolve(&VariableSet::default(), None)
                .color,
            None
        );
        let dependencies = reads.finish();
        let hovered = fixture(&root_facts, StateSet::HOVER, &[]);
        assert!(!dependencies.is_valid(fixture_element(&hovered, 0, &SelectorReads::default())));
        let hovered_reads = SelectorReads::default();
        let hovered_target = CssElement(fixture_element(&hovered, 0, &hovered_reads));
        let resolved = resolver
            .matching(
                &mut cache,
                key.clone(),
                &plan,
                ui_css::MatchTarget::new(hovered_target, &pseudo),
            )
            .unwrap()
            .declarations
            .resolve(&VariableSet::default(), None);
        assert_eq!(resolved.color, Some(Color::rgb(0.0, 0.0, 1.0)));
        assert_eq!(resolved.opacity, None);
        let hovered_pseudo = [ui_css::PseudoState {
            states: StateSet::HOVER,
            ..pseudo[0]
        }];
        let resolved = resolver
            .matching(
                &mut cache,
                key.clone(),
                &plan,
                ui_css::MatchTarget::new(hovered_target, &hovered_pseudo),
            )
            .unwrap()
            .declarations
            .resolve(&VariableSet::default(), None);
        assert_eq!(resolved.opacity, Some(0.5));
        let after = [ui_css::PseudoState {
            kind: ui_css::PseudoElement::After,
            states: StateSet::NONE,
        }];
        let resolved = resolver
            .matching(
                &mut cache,
                key.clone(),
                &plan,
                ui_css::MatchTarget::new(hovered_target, &after),
            )
            .unwrap()
            .declarations
            .resolve(&VariableSet::default(), None);
        assert_eq!(resolved.color, Some(Color::from_rgba8(0, 128, 0, 255)));
        let unchanged = resolver.match_count.get();
        let replay = SelectorReads::default();
        resolver
            .matching(
                &mut cache,
                key,
                &plan,
                ui_css::MatchTarget::new(
                    CssElement(fixture_element(&hovered, 0, &replay)),
                    &pseudo,
                ),
            )
            .unwrap();
        assert_eq!(resolver.match_count.get(), unchanged);
        assert!(
            !replay
                .finish()
                .is_valid(fixture_element(&initial, 0, &SelectorReads::default()))
        );
    }

    #[test]
    fn an_ancestor_hover_rematches_only_the_subtree_that_reads_it() {
        let env = root_style_env(
            None,
            Some(&style(
                ".root { &:is(:where(:hover)) { :is(.label):not(.excluded) { color: #0000ff; } } color: #ff0000; }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let root_facts = facts(Some(Class::str("root")));
        let child_facts = facts(Some(Class::str("label")));
        let root = resolve(
            &resolver,
            &env,
            &root_facts,
            StateSet::NONE,
            &[],
            None,
            &mut StyleSink::default(),
        );
        let plain_ancestry = [ancestor(root_facts.clone())];
        resolve(
            &resolver,
            &env,
            &child_facts,
            StateSet::NONE,
            &plain_ancestry,
            Some(&root),
            &mut StyleSink::default(),
        );
        assert_eq!(resolver.match_count.get(), 2);

        let hovered_root = resolve(
            &resolver,
            &env,
            &root_facts,
            StateSet::HOVER,
            &[],
            None,
            &mut StyleSink::default(),
        );
        assert!(
            Rc::ptr_eq(&root, &hovered_root),
            "an ancestor-position state does not change the ancestor's own match"
        );
        assert_eq!(resolver.match_count.get(), 2);

        let hovered_ancestry = [StyleNode {
            facts: root_facts.clone(),
            state: StateSet::HOVER,
        }];
        let mut sink = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &child_facts,
            StateSet::NONE,
            &hovered_ancestry,
            Some(&hovered_root),
            &mut sink,
        );
        let mut expected = StyleSink::default();
        expected.ink(Color::from_rgba8(0, 0, 255, 255));
        assert_eq!(sink, expected);
        assert_eq!(
            resolver.match_count.get(),
            3,
            "only the child whose ancestor compound names hover rematches"
        );
    }

    #[test]
    fn a_class_no_selector_names_reuses_the_matched_declarations() {
        let env = root_style_env(None, Some(&style(".root { color: #ff0000; }")));
        let resolver = CssStyleResolver::new();
        let named = facts(Some(Class::str("root")));
        let mut classes = named.classes.clone();
        classes.push(Class::str("unused"));
        let unnamed = StyleFacts {
            classes,
            ..StyleFacts::default()
        };
        let first = resolve(
            &resolver,
            &env,
            &named,
            StateSet::NONE,
            &[],
            None,
            &mut StyleSink::default(),
        );
        let second = resolve(
            &resolver,
            &env,
            &unnamed,
            StateSet::NONE,
            &[],
            None,
            &mut StyleSink::default(),
        );

        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(resolver.match_count.get(), 1);
    }

    #[test]
    fn a_scope_region_resolves_through_the_retained_ancestry_path() {
        let env = root_style_env(
            None,
            Some(&style(
                ".card { @scope (&:not(:checked)) to (> .body:not(:hover)) { .title { color: #ff0000; } } }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let card = ancestor(facts(Some(Class::str("card"))));
        let body = ancestor(facts(Some(Class::str("body"))));
        let other = ancestor(facts(Some(Class::str("other"))));
        let title = facts(Some(Class::str("title")));

        let mut inside = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &title,
            StateSet::NONE,
            std::slice::from_ref(&card),
            None,
            &mut inside,
        );
        let mut expected = StyleSink::default();
        expected.ink(Color::from_rgba8(255, 0, 0, 255));
        assert_eq!(inside, expected);

        let mut outside = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &title,
            StateSet::NONE,
            std::slice::from_ref(&other),
            None,
            &mut outside,
        );
        assert_eq!(outside, StyleSink::default(), "no root means no match");

        let mut limited = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &title,
            StateSet::NONE,
            &[card.clone(), body.clone()],
            None,
            &mut limited,
        );
        assert_eq!(
            limited,
            StyleSink::default(),
            "the limit excludes the subtree"
        );
        let mut hovered_body = body.clone();
        hovered_body.state = StateSet::HOVER;
        let mut hovered = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &title,
            StateSet::NONE,
            &[card.clone(), hovered_body.clone()],
            None,
            &mut hovered,
        );
        assert_eq!(hovered, expected);
        let mut checked_card = card.clone();
        checked_card.state = StateSet::CHECKED;
        let mut excluded = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &title,
            StateSet::NONE,
            &[checked_card, hovered_body.clone()],
            None,
            &mut excluded,
        );
        assert_eq!(excluded, StyleSink::default());
        let matches = resolver.match_count.get();
        let mut repeated = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &title,
            StateSet::FOCUS,
            &[card, hovered_body],
            None,
            &mut repeated,
        );
        assert_eq!(repeated, expected);
        assert_eq!(resolver.match_count.get(), matches);
    }

    #[test]
    fn a_restyle_cascades_each_element_once() {
        let env = root_style_env(None, Some(&style("div { color: #ff0000; }")));
        let resolver = CssStyleResolver::new();
        let empty = StyleFacts::default();
        let root = resolve(
            &resolver,
            &env,
            &empty,
            StateSet::NONE,
            &[],
            None,
            &mut StyleSink::default(),
        );
        let level_one = [ancestor(empty.clone())];
        let middle = resolve(
            &resolver,
            &env,
            &empty,
            StateSet::NONE,
            &level_one,
            Some(&root),
            &mut StyleSink::default(),
        );
        let level_two = [ancestor(empty.clone()), ancestor(empty.clone())];
        let _leaf = resolve(
            &resolver,
            &env,
            &empty,
            StateSet::NONE,
            &level_two,
            Some(&middle),
            &mut StyleSink::default(),
        );

        assert_eq!(
            resolver.match_count.get(),
            3,
            "three elements cascade once each, not once per path prefix"
        );
        resolve(
            &resolver,
            &env,
            &empty,
            StateSet::NONE,
            &level_two,
            Some(&middle),
            &mut StyleSink::default(),
        );
        assert_eq!(
            resolver.match_count.get(),
            3,
            "an unchanged second pass reuses all three records"
        );
    }

    #[test]
    fn an_inherited_value_comes_from_the_parent_resolved_style() {
        let env = root_style_env(
            None,
            Some(&style(
                ".root { color: #ff0000; background-color: #0000ff; }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let viewport = Size::new(800.0, 600.0);
        let root_facts = facts(Some(Class::str("root")));
        let child_facts = facts(None);
        let ancestors = [ancestor(root_facts.clone())];

        let root = resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&root_facts, StateSet::NONE, &[]),
                    0,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut Vec::new(),
                viewport,
                parent: None,
                needs: StyleNeeds::ALL,
            },
            &mut StyleSink::default(),
        );
        let child = resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&child_facts, StateSet::NONE, &ancestors),
                    ancestors.len(),
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut Vec::new(),
                viewport,
                parent: Some(&root),
                needs: StyleNeeds::ALL,
            },
            &mut StyleSink::default(),
        );
        // A third element with no facts of its own computes exactly the child's style,
        // so the resolver hands back the child's snapshot instead of a new one.
        let bare = resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(
                        &child_facts,
                        StateSet::NONE,
                        &[ancestor(root_facts.clone()), ancestor(child_facts.clone())],
                    ),
                    2,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut Vec::new(),
                viewport,
                parent: Some(&child),
                needs: StyleNeeds::ALL,
            },
            &mut StyleSink::default(),
        );

        assert!(
            Rc::ptr_eq(&child, &bare),
            "an equal style shares the snapshot"
        );

        let root = root.as_ref().downcast_ref::<ComputedStyle>().expect("root");
        let child = child
            .as_ref()
            .downcast_ref::<ComputedStyle>()
            .expect("child");
        assert_eq!(root.color, Some(Color::from_rgba8(255, 0, 0, 255)));
        assert_eq!(
            root.background_color,
            Some(Color::from_rgba8(0, 0, 255, 255))
        );
        // The colour inherits from the parent snapshot; a background does not.
        assert_eq!(child.color, Some(Color::from_rgba8(255, 0, 0, 255)));
        assert_eq!(child.background_color, None);
    }

    #[test]
    fn an_inherited_change_reuses_the_matched_declarations() {
        let env = root_style_env(None, Some(&style(".root { color: #ff0000; }")));
        let resolver = CssStyleResolver::new();
        let viewport = Size::new(800.0, 600.0);
        let root_facts = facts(Some(Class::str("root")));
        let child_facts = facts(None);
        let ancestors = [ancestor(root_facts.clone())];

        let root = resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&root_facts, StateSet::NONE, &[]),
                    0,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut Vec::new(),
                viewport,
                parent: None,
                needs: StyleNeeds::ALL,
            },
            &mut StyleSink::default(),
        );
        let mut reads = Vec::new();
        resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&child_facts, StateSet::NONE, &ancestors),
                    ancestors.len(),
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut reads,
                viewport,
                parent: Some(&root),
                needs: StyleNeeds::ALL,
            },
            &mut StyleSink::default(),
        );
        assert_eq!(resolver.match_count.get(), 2);

        let mut changed_style = ComputedStyle::default();
        changed_style.color = Some(Color::rgb(0.0, 0.0, 1.0));
        let changed: Rc<dyn Any> = Rc::new(changed_style);
        let mut sink = StyleSink::default();
        let mut reads = Vec::new();
        resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&child_facts, StateSet::NONE, &ancestors),
                    ancestors.len(),
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut reads,
                viewport,
                parent: Some(&changed),
                needs: StyleNeeds::ALL,
            },
            &mut sink,
        );

        let mut expected = StyleSink::default();
        expected.ink(Color::rgb(0.0, 0.0, 1.0));
        let mut dependencies = ui_core::style::StyleDependencies::NONE;
        dependencies.set_parent(ui_core::PaintProperty::Color, true);
        expected.dependencies(dependencies);
        assert_eq!(
            resolver.match_count.get(),
            2,
            "a moved parent snapshot reuses the match and only resolves inheritance"
        );
        assert_eq!(sink, expected, "the child takes the parent's new ink");
    }

    #[test]
    fn equal_inputs_share_a_snapshot_without_rematching() {
        let env = root_style_env(None, Some(&style(".root { color: #ff0000; }")));
        let resolver = CssStyleResolver::new();
        let viewport = Size::new(800.0, 600.0);
        let root_facts = facts(Some(Class::str("root")));

        let mut reads = Vec::new();
        let first = resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&root_facts, StateSet::NONE, &[]),
                    0,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut reads,
                viewport,
                parent: None,
                needs: StyleNeeds::ALL,
            },
            &mut StyleSink::default(),
        );
        let mut reads = Vec::new();
        let second = resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&root_facts, StateSet::NONE, &[]),
                    0,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut reads,
                viewport,
                parent: None,
                needs: StyleNeeds::ALL,
            },
            &mut StyleSink::default(),
        );

        assert!(
            Rc::ptr_eq(&first, &second),
            "equal inputs reuse the resolved snapshot"
        );
        assert_eq!(
            resolver.match_count.get(),
            1,
            "the second resolve matches no selector"
        );

        for color in [Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0)] {
            let mut inputs = ui_core::style::StyleInputs::new();
            inputs.set(InlineStyle::new(vec![ui_css::Declaration::Color(
                ui_css::Value::Literal(color),
            )]));
            let result = resolver.style(
                StyleInput {
                    parts: &[],
                    formatting: Default::default(),
                    authored: &Default::default(),
                    inputs: &inputs,
                    input_reads: &mut Vec::new(),
                    element: fixture_element(
                        &fixture(&root_facts, StateSet::NONE, &[]),
                        0,
                        &SelectorReads::default(),
                    ),
                    env: Some(&env),
                    reads: &mut Vec::new(),
                    viewport,
                    parent: None,
                    needs: StyleNeeds::ALL,
                },
                &mut StyleSink::default(),
            );
            assert_eq!(
                result
                    .downcast_ref::<ComputedStyle>()
                    .expect("CSS style")
                    .color,
                Some(color)
            );
        }
        assert_eq!(
            resolver.match_count.get(),
            1,
            "node inputs do not change selector matching"
        );
    }

    #[test]
    fn a_viewport_change_rematches_a_media_rule() {
        let env = root_style_env(
            None,
            Some(&style(
                "@media (max-width: 600px) { .root { color: #ff0000; } } \
                 @media (min-width: 600px) { @layer first {} } \
                 @layer second, first; \
                 @layer first { .root { width: 40px; } } \
                 @layer second { .root { width: 80px; } }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let root_facts = facts(Some(Class::str("root")));
        let mut narrow = StyleSink::default();
        let mut reads = Vec::new();
        resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&root_facts, StateSet::NONE, &[]),
                    0,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut reads,
                viewport: Size::new(500.0, 600.0),
                parent: None,
                needs: StyleNeeds::ALL,
            },
            &mut narrow,
        );
        let mut wide = StyleSink::default();
        let mut reads = Vec::new();
        resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&root_facts, StateSet::NONE, &[]),
                    0,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut reads,
                viewport: Size::new(800.0, 600.0),
                parent: None,
                needs: StyleNeeds::ALL,
            },
            &mut wide,
        );

        let mut expected = StyleSink::default();
        expected.ink(Color::from_rgba8(255, 0, 0, 255));
        expected.width(ui_core::layout::AxisSize::sized(ui_core::layout::Len::Px(
            40.0,
        )));
        assert_eq!(narrow, expected);
        let mut expected = StyleSink::default();
        expected.width(ui_core::layout::AxisSize::sized(ui_core::layout::Len::Px(
            80.0,
        )));
        assert_eq!(
            wide, expected,
            "media reconstructs first occurrence, not just matching rules"
        );
        assert_eq!(
            resolver.match_count.get(),
            2,
            "the viewport is part of the match key"
        );
    }

    #[test]
    fn a_text_leaf_does_not_lower_a_box_property() {
        let env = root_style_env(
            None,
            Some(&style(
                ".root { color: #ff0000; background-color: #0000ff; border-radius: 6px; }",
            )),
        );
        let resolver = CssStyleResolver::new();
        let root_facts = facts(Some(Class::str("root")));
        let mut sink = StyleSink::default();
        let mut reads = Vec::new();
        resolver.style(
            StyleInput {
                parts: &[],
                formatting: Default::default(),
                authored: &Default::default(),
                element: fixture_element(
                    &fixture(&root_facts, StateSet::NONE, &[]),
                    0,
                    &SelectorReads::default(),
                ),
                inputs: &ui_core::style::StyleInputs::default(),
                input_reads: &mut Vec::new(),
                env: Some(&env),
                reads: &mut reads,
                viewport: Size::new(800.0, 600.0),
                parent: None,
                needs: StyleNeeds::INK,
            },
            &mut sink,
        );

        let mut expected = StyleSink::default();
        expected.ink(Color::from_rgba8(255, 0, 0, 255));
        assert_eq!(sink, expected);
    }

    #[test]
    fn a_cursor_declaration_reaches_the_sink_and_its_children() {
        let env = root_style_env(None, Some(&style(".parent { cursor: text; }")));
        let resolver = CssStyleResolver::new();
        let mut root_sink = StyleSink::default();
        let root = resolve(
            &resolver,
            &env,
            &facts(Some(Class::str("parent"))),
            StateSet::NONE,
            &[],
            None,
            &mut root_sink,
        );
        let mut expected = StyleSink::default();
        expected.cursor(ui_core::CursorShape::Text);
        assert_eq!(root_sink, expected);

        let mut child_sink = StyleSink::default();
        resolve(
            &resolver,
            &env,
            &StyleFacts::default(),
            StateSet::NONE,
            &[ancestor(facts(Some(Class::str("parent"))))],
            Some(&root),
            &mut child_sink,
        );
        assert_eq!(child_sink, expected, "cursor inherits");
    }
}
