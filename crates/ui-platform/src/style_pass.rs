//! The application API's style pass.
//!
//! The retained tree is the styling tree. This resolver turns its selector facts into
//! an `ElementMeta` path, reads the sheets and variables installed through `Env`, runs
//! the CSS cascade and lowers the result into the view `Decl`. `ui-core` only calls the
//! neutral [`StyleResolver`]; it never learns a selector.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use ui_core::env::{Env, Props};
use ui_core::style::{StyleInput, StyleResolver, StyleSink};
use ui_core::view::{StyleEnv, WidgetState};
use ui_core::SignalStamp;
use ui_css::{
    ColorScheme, ComputedStyle, ElementMeta, Origin, StateSet, StyleSheet, Symbol, VariableSet,
};

/// Sheets parsed once per source, keyed by the `Arc` the declaration owns.
type SheetCache = RefCell<HashMap<usize, (Arc<str>, Arc<StyleSheet>)>>;

/// The CSS resolver installed on the template lane.
pub struct CssStyleResolver {
    sheets: SheetCache,
}

impl CssStyleResolver {
    pub fn new() -> Self {
        Self {
            sheets: RefCell::new(HashMap::new()),
        }
    }

    fn sheet(&self, css: &Arc<str>) -> Arc<StyleSheet> {
        let key = Arc::as_ptr(css) as *const () as usize;
        if let Some((_, sheet)) = self.sheets.borrow().get(&key) {
            return Arc::clone(sheet);
        }
        let (sheet, diagnostics) = StyleSheet::parse_lenient(css, Origin::App);
        for diagnostic in diagnostics.iter() {
            log::warn!("ignoring a stylesheet declaration: {diagnostic}");
        }
        let sheet = Arc::new(sheet);
        self.sheets
            .borrow_mut()
            .insert(key, (Arc::clone(css), Arc::clone(&sheet)));
        sheet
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

fn state_set(state: WidgetState) -> StateSet {
    let mut set = StateSet::NONE;
    if state.hovered {
        set = set.union(StateSet::HOVER);
    }
    if state.pressed {
        set = set.union(StateSet::ACTIVE);
    }
    if state.focused {
        set = set.union(StateSet::FOCUS);
    }
    if state.focus_visible {
        set = set.union(StateSet::FOCUS_VISIBLE);
    }
    if state.disabled {
        set = set.union(StateSet::DISABLED);
    }
    if state.selected {
        set = set.union(StateSet::SELECTED);
    }
    set
}

fn theme_preference(env: Option<&Env>, reads: &mut Vec<SignalStamp>) -> Option<ui_core::view::ThemePreference> {
    let env = env?;
    if let Some(signal) = env.property::<ui_core::Signal<ui_core::view::ThemePreference>>() {
        reads.push(signal.stamp());
        return Some(signal.peek());
    }
    env.property::<ui_core::view::ThemePreference>().copied()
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
    let env = env?;
    if let Some(signal) = env.property::<ui_core::Signal<ui_core::view::MotionPreference>>() {
        reads.push(signal.stamp());
        return Some(signal.peek());
    }
    env.property::<ui_core::view::MotionPreference>().copied()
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
        let reads = input.reads;
        let parent = input
            .parent
            .and_then(|value| value.downcast_ref::<ComputedStyle>());
        let mut sheets: Vec<Arc<StyleSheet>> = Vec::new();
        let mut class_lists: Vec<Vec<Symbol>> = input
            .ancestry
            .iter()
            .map(|node| {
                node.facts
                    .classes
                    .iter()
                    .map(|class| Symbol::from_u64(class.as_u64()))
                    .collect()
            })
            .collect();
        class_lists.push(
            input
                .facts
                .classes
                .iter()
                .map(|class| Symbol::from_u64(class.as_u64()))
                .collect(),
        );
        let mut style_variables: Option<VariableSet> = None;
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
                    for css in styles.sheets() {
                        sheets.push(self.sheet(css));
                    }
                } else if let Some(signal) = layer.own_property::<ui_core::Signal<StyleEnv>>() {
                    // A sheet provider: the value is read live, so a write re-resolves
                    // without re-running the scope that installed the provider.
                    reads.push(signal.stamp());
                    signal.peek_with(|styles| {
                        for css in styles.sheets() {
                            sheets.push(self.sheet(css));
                        }
                    });
                }
                if style_variables.is_none() {
                    style_variables = variables_from_env(Some(layer));
                }
            }
            context.color_scheme = color_scheme(Some(env), &mut *reads);
            context.reduced_motion = reduced_motion(Some(env), &mut *reads);
        }
        let mut metas: Vec<ElementMeta<'_>> = input
            .ancestry
            .iter()
            .enumerate()
            .map(|(index, node)| ElementMeta {
                type_name: None,
                role: node.facts.role.map(|role| Symbol::of(role.name())),
                id: node.facts.node_id.map(|id| Symbol::from_u64(id.as_u64())),
                classes: &class_lists[index],
                states: state_set(node.state),
                scope: None,
            })
            .collect();
        metas.push(ElementMeta {
            type_name: None,
            role: input.facts.role.map(|role| Symbol::of(role.name())),
            id: input.facts.node_id.map(|id| Symbol::from_u64(id.as_u64())),
            classes: &class_lists[input.ancestry.len()],
            states: state_set(input.state),
            scope: None,
        });
        let variables = style_variables.unwrap_or_default();
        let borrowed: Vec<&StyleSheet> = sheets.iter().map(|sheet| sheet.as_ref()).collect();
        // The parent is the nearest ancestor's resolved style from this pass, so one
        // cascade produces the element's own style and inheritance is the parent argument.
        let resolved = ComputedStyle::cascade(&borrowed, &metas, &context, &variables, parent);
        resolved.lower_into_sink(sink);
        match input.parent {
            // An element whose computed style equals its parent's shares the parent's
            // snapshot, so a uniform subtree stays on one allocation and its descendants
            // can reuse their records.
            Some(parent) if parent.downcast_ref::<ComputedStyle>() == Some(&resolved) => {
                Rc::clone(parent)
            }
            _ => Rc::new(resolved),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_core::geom::Size;
    use ui_core::style::StyleNode;
    use ui_core::view::{Class, StyleFacts};
    use ui_core::Color;

    fn facts(class: Option<Class>) -> StyleFacts {
        StyleFacts {
            classes: class.into_iter().collect(),
            ..StyleFacts::default()
        }
    }

    fn ancestor(facts: StyleFacts) -> StyleNode {
        StyleNode {
            facts,
            state: WidgetState::default(),
        }
    }

    #[test]
    fn an_inherited_value_comes_from_the_parent_resolved_style() {
        let env = root_style_env(
            None,
            Some(&StyleEnv::from(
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
                facts: &root_facts,
                state: WidgetState::default(),
                env: Some(&env),
                reads: &mut Vec::new(),
                ancestry: &[],
                viewport,
                parent: None,
            },
            &mut StyleSink::default(),
        );
        let child = resolver.style(
            StyleInput {
                facts: &child_facts,
                state: WidgetState::default(),
                env: Some(&env),
                reads: &mut Vec::new(),
                ancestry: &ancestors,
                viewport,
                parent: Some(&root),
            },
            &mut StyleSink::default(),
        );
        // A third element with no facts of its own computes exactly the child's style,
        // so the resolver hands back the child's snapshot instead of a new one.
        let bare = resolver.style(
            StyleInput {
                facts: &child_facts,
                state: WidgetState::default(),
                env: Some(&env),
                reads: &mut Vec::new(),
                ancestry: &[ancestor(root_facts.clone()), ancestor(child_facts.clone())],
                viewport,
                parent: Some(&child),
            },
            &mut StyleSink::default(),
        );

        assert!(Rc::ptr_eq(&child, &bare), "an equal style shares the snapshot");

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
}
