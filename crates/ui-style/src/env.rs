//! The style context a subtree resolves its tokens in.

use std::sync::Arc;

use ui_core::env::{Env, Props};

/// The nearest style context on the chain, or `None` when no layer states one.
pub fn scope(env: &Env) -> Option<StyleScope> {
    env.property::<StyleScope>().copied()
}

/// A layer that states the style context beside its opaque parameter.
pub fn with_scope<P: 'static + Send + Sync>(
    parent: Option<Arc<Env>>,
    scope: StyleScope,
    params: P,
) -> Arc<Env> {
    let mut props = Props::new();
    props.set(scope);
    Env::with_props(parent, params, props)
}

/// A layer that states both a style context and typed properties.
pub fn with_scope_and_props<P: 'static + Send + Sync>(
    parent: Option<Arc<Env>>,
    scope: StyleScope,
    params: P,
    mut props: Props,
) -> Arc<Env> {
    props.set(scope);
    Env::with_props(parent, params, props)
}

/// The context a subtree resolves its style in: which appearance, and any transition in flight.
/// `Env` carries it, so a family kit need not repeat these three fields in its own parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleScope {
    pub appearance: ui_design::Appearance,
    /// Appearance to blend from while a theme transition runs; `None` means no transition.
    pub theme_from: Option<ui_design::Appearance>,
    /// Transition progress, 0..=1; 1 means fully `appearance`.
    pub theme_t: f32,
}

impl Default for StyleScope {
    fn default() -> Self {
        Self {
            appearance: ui_design::Appearance::Light,
            theme_from: None,
            theme_t: 1.0,
        }
    }
}

impl StyleScope {
    /// A plain context for `appearance`, with no transition running.
    pub const fn new(appearance: ui_design::Appearance) -> Self {
        Self {
            appearance,
            theme_from: None,
            theme_t: 1.0,
        }
    }

    /// The nearest scope on the chain, or the standard light context.
    pub fn of(env: &Env) -> Self {
        scope(env).unwrap_or_default()
    }

    /// The same context with no transition when the transition is over or a no-op.
    pub fn settled(self) -> Self {
        let theme_t = self.theme_t.clamp(0.0, 1.0);
        let theme_from = self
            .theme_from
            .filter(|from| *from != self.appearance && theme_t < 1.0);
        Self {
            appearance: self.appearance,
            theme_from,
            theme_t,
        }
    }
}
