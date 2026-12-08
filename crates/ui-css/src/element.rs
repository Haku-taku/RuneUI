//! What a built element tells a selector, and the sheets its build resolves against.
//!
//! Both ride on `Env`: an [`ElementStyle`] layer marks one element, a
//! [`StyleEnv`] layer installs the sheets and variables for its subtree. The
//! widget layer interprets the properties; `ui-core` only inherits them, so the
//! ancestry a descendant selector needs is the chain of element layers itself.

use std::sync::Arc;

use ui_core::Env;
use ui_core::env::Props;
use ui_core::foundation::geom::Size;

use crate::cascade::cascade_tree;
use crate::computed::ComputedStyle;
use crate::matching::{ElementMeta, SelectorTree};
use crate::media::StyleContext;
use crate::sheet::{CompiledSheet, Origin, ScopeId, StateSet, StyleSheet};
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

    pub fn sheets(&self) -> &[Sheet] {
        &self.sheets
    }

    pub fn variable_set(&self) -> &VariableSet {
        &self.variables
    }

    /// Parse one text sheet into a shared IR entry.
    pub fn parse(css: &str) -> Result<Self, crate::Diagnostics> {
        let sheet = StyleSheet::parse(css, Origin::App)?;
        Ok(Self::new().sheet(Arc::new(sheet)))
    }

    /// Parse what is valid and keep the diagnostics for the caller.
    pub fn parse_lenient(css: &str) -> (Self, crate::Diagnostics) {
        let (sheet, diagnostics) = StyleSheet::parse_lenient(css, Origin::App);
        (Self::new().sheet(Arc::new(sheet)), diagnostics)
    }
}

impl From<CompiledSheet> for Sheet {
    fn from(sheet: CompiledSheet) -> Self {
        Self::Static(sheet.sheet())
    }
}

impl From<CompiledSheet> for StyleEnv {
    fn from(sheet: CompiledSheet) -> Self {
        Self::new().sheet(sheet)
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
            role: None,
            id: layer.id,
            classes: &layer.classes,
            states: StateSet::NONE,
            scope,
        });
    }
    if let Some(last) = path.last_mut() {
        last.states = states;
    }

    let parents: Vec<_> = (0..path.len()).map(|index| index.checked_sub(1)).collect();
    let tree = SelectorTree::new(&path, &parents)?;
    let element = tree.element(path.len().checked_sub(1)?)?;
    Some(cascade_tree(
        &sheets,
        element,
        &context,
        &styles.variables,
        None,
    ))
}
