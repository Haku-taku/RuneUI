//! What a built element tells a selector, and the sheets its build resolves against.
//!
//! Both ride on `Env`: an [`ElementStyle`] layer marks one element, a
//! [`StyleEnv`] layer installs the sheets and variables for its subtree. The
//! widget layer interprets the properties; `ui-core` only inherits them, so the
//! ancestry a descendant selector needs is the chain of element layers itself.

use std::sync::Arc;

use ui_core::Env;
use ui_core::env::Props;
use ui_core::geom::Size;

use crate::computed::ComputedStyle;
use crate::matching::ElementMeta;
use crate::media::StyleContext;
use crate::sheet::{ScopeId, StateSet, StyleSheet};
use crate::symbol::Symbol;
use crate::variable::VariableSet;

/// The selector-visible facts one element declares about itself.
///
/// The id is the CSS id (`#composer`), not the engine's node id, which is an
/// opaque hash the sheet cannot name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElementStyle {
    id: Option<Symbol>,
    type_name: Option<Symbol>,
    classes: Vec<Symbol>,
    scope: Option<ScopeId>,
}

impl ElementStyle {
    pub fn new() -> Self {
        Self::default()
    }

    /// An id selector (`#composer`).
    pub fn id(mut self, name: impl Into<Symbol>) -> Self {
        self.id = Some(name.into());
        self
    }

    /// A type selector (`button`).
    pub fn type_name(mut self, name: impl Into<Symbol>) -> Self {
        self.type_name = Some(name.into());
        self
    }

    /// One class selector (`.primary`).
    pub fn class(mut self, name: impl Into<Symbol>) -> Self {
        self.classes.push(name.into());
        self
    }

    /// The component scope this element opens; descendants inherit it.
    pub fn scope(mut self, scope: impl Into<ScopeId>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    pub fn classes(&self) -> &[Symbol] {
        &self.classes
    }
}

/// One sheet a style layer installs.
///
/// A macro-compiled sheet is already `'static`; one parsed at runtime is owned
/// here. Both reach the cascade as one `&StyleSheet`.
#[derive(Clone)]
pub enum Sheet {
    Static(&'static StyleSheet),
    Shared(Arc<StyleSheet>),
}

impl Sheet {
    pub fn as_sheet(&self) -> &StyleSheet {
        match self {
            Self::Static(sheet) => sheet,
            Self::Shared(sheet) => sheet,
        }
    }
}

impl From<&'static StyleSheet> for Sheet {
    fn from(sheet: &'static StyleSheet) -> Self {
        Self::Static(sheet)
    }
}

impl From<Arc<StyleSheet>> for Sheet {
    fn from(sheet: Arc<StyleSheet>) -> Self {
        Self::Shared(sheet)
    }
}

/// The sheets and typed variables a subtree resolves against.
#[derive(Clone, Default)]
pub struct StyleEnv {
    sheets: Vec<Sheet>,
    variables: VariableSet,
}

impl StyleEnv {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sheet(mut self, sheet: impl Into<Sheet>) -> Self {
        self.sheets.push(sheet.into());
        self
    }

    pub fn variables(mut self, variables: VariableSet) -> Self {
        self.variables = variables;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.sheets.is_empty()
    }
}

/// A scope layer that marks one element for selectors.
pub fn element_layer(parent: Option<Arc<Env>>, style: ElementStyle) -> Arc<Env> {
    let mut props = Props::new();
    props.set(style);
    Env::with_props(parent, (), props)
}

/// A scope layer that installs `styles` for its subtree.
pub fn sheet_layer(parent: Option<Arc<Env>>, styles: StyleEnv) -> Arc<Env> {
    let mut props = Props::new();
    props.set(styles);
    Env::with_props(parent, (), props)
}

/// Resolve the style the element marked `own` receives under `env`.
///
/// Element layers between the root and `own` are its ancestors, outermost
/// first; a layer that marks no element is skipped because no selector can
/// name it. `states` belongs to `own` alone — the build knows nothing about an
/// ancestor's hover — and `viewport` feeds the size media conditions.
///
/// Returns `None` when the subtree carries no sheet.
pub fn cascade_element(
    env: &Env,
    own: &ElementStyle,
    states: StateSet,
    viewport: Option<Size>,
) -> Option<ComputedStyle> {
    let styles = env.property::<StyleEnv>()?;
    if styles.sheets.is_empty() {
        return None;
    }
    let sheets: Vec<&StyleSheet> = styles.sheets.iter().map(Sheet::as_sheet).collect();
    let context = StyleContext::from_env(env, viewport);

    let mut layers: Vec<&ElementStyle> = Vec::new();
    let mut cursor = Some(env);
    while let Some(layer) = cursor {
        if let Some(style) = layer.own_property::<ElementStyle>() {
            layers.push(style);
        }
        cursor = layer.parent().map(|parent| parent.as_ref());
    }
    layers.reverse();
    layers.push(own);

    let mut scope = None;
    let mut path = Vec::with_capacity(layers.len());
    for layer in layers {
        // A scope opened on a layer covers every element below it.
        scope = layer.scope.or(scope);
        path.push(ElementMeta {
            type_name: layer.type_name,
            id: layer.id,
            classes: &layer.classes,
            states: StateSet::NONE,
            scope,
        });
    }
    if let Some(last) = path.last_mut() {
        last.states = states;
    }

    // Each prefix resolves with the previous prefix as its parent, which is what
    // an inherited property (`cursor`) travels along.
    let mut resolved: Option<ComputedStyle> = None;
    for end in 1..=path.len() {
        resolved = Some(ComputedStyle::cascade(
            &sheets,
            &path[..end],
            &context,
            &styles.variables,
            resolved.as_ref(),
        ));
    }
    resolved
}
