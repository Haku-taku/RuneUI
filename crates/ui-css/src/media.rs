//! Media conditions and the style context they read.

use ui_core::Env;
use ui_core::MotionPreference;
use ui_core::geom::Size;
use ui_design::Appearance;

/// The light/dark axis of `prefers-color-scheme`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

impl From<Appearance> for ColorScheme {
    fn from(appearance: Appearance) -> Self {
        match appearance {
            Appearance::Light => Self::Light,
            Appearance::Dark => Self::Dark,
        }
    }
}

/// What a media condition may ask about, taken from the environment and the surface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StyleContext {
    pub color_scheme: ColorScheme,
    pub reduced_motion: bool,
    /// The surface or window size; size conditions do not match without one.
    pub viewport: Option<Size>,
}

impl StyleContext {
    /// The context `env` describes: appearance from the nearest `StyleScope`, reduced
    /// motion from the motion property. Process globals are never consulted.
    pub fn from_env(env: &Env, viewport: Option<Size>) -> Self {
        let scope = ui_style::scope(env).unwrap_or_default();
        let motion = env
            .property::<MotionPreference>()
            .copied()
            .unwrap_or_default();
        Self {
            color_scheme: scope.appearance.into(),
            reduced_motion: motion.reduce,
            viewport,
        }
    }
}

/// One condition of a media query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaCondition {
    ColorScheme(ColorScheme),
    ReducedMotion(bool),
    MinWidth(f32),
    MaxWidth(f32),
    MinHeight(f32),
    MaxHeight(f32),
}

impl MediaCondition {
    pub fn matches(self, context: &StyleContext) -> bool {
        match self {
            Self::ColorScheme(scheme) => context.color_scheme == scheme,
            Self::ReducedMotion(reduce) => context.reduced_motion == reduce,
            Self::MinWidth(width) => context.viewport.is_some_and(|size| size.w >= width),
            Self::MaxWidth(width) => context.viewport.is_some_and(|size| size.w <= width),
            Self::MinHeight(height) => context.viewport.is_some_and(|size| size.h >= height),
            Self::MaxHeight(height) => context.viewport.is_some_and(|size| size.h <= height),
        }
    }
}

/// A conjunction of conditions; an empty query always matches.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaQuery {
    conditions: Vec<MediaCondition>,
}

impl MediaQuery {
    pub fn new(conditions: Vec<MediaCondition>) -> Self {
        Self { conditions }
    }

    pub fn color_scheme(scheme: ColorScheme) -> Self {
        Self::new(vec![MediaCondition::ColorScheme(scheme)])
    }

    pub fn reduced_motion(reduce: bool) -> Self {
        Self::new(vec![MediaCondition::ReducedMotion(reduce)])
    }

    pub fn min_width(width: f32) -> Self {
        Self::new(vec![MediaCondition::MinWidth(width)])
    }

    pub fn max_width(width: f32) -> Self {
        Self::new(vec![MediaCondition::MaxWidth(width)])
    }

    pub fn min_height(height: f32) -> Self {
        Self::new(vec![MediaCondition::MinHeight(height)])
    }

    pub fn max_height(height: f32) -> Self {
        Self::new(vec![MediaCondition::MaxHeight(height)])
    }

    pub fn matches(&self, context: &StyleContext) -> bool {
        self.conditions
            .iter()
            .all(|condition| condition.matches(context))
    }

    /// Both queries must hold.
    ///
    /// Nested `@media` blocks combine this way, so the inner rules carry one
    /// conjunction instead of a second evaluation site.
    pub fn and(mut self, other: Self) -> Self {
        self.conditions.extend(other.conditions);
        self
    }

    pub fn conditions(&self) -> &[MediaCondition] {
        &self.conditions
    }
}

#[cfg(test)]
mod tests {
    use ui_core::Props;
    use ui_core::geom::Size;
    use ui_design::Appearance;
    use ui_style::StyleScope;

    use super::{ColorScheme, MediaQuery, StyleContext};

    #[test]
    fn the_context_reads_appearance_and_motion_from_the_environment() {
        let mut props = Props::new();
        props.set(ui_core::MotionPreference::new(true, 1.0));
        let env =
            ui_style::with_scope_and_props(None, StyleScope::new(Appearance::Dark), (), props);

        let context = StyleContext::from_env(&env, Some(Size::new(800.0, 600.0)));
        assert_eq!(context.color_scheme, ColorScheme::Dark);
        assert!(context.reduced_motion);
        assert!(MediaQuery::color_scheme(ColorScheme::Dark).matches(&context));
        assert!(!MediaQuery::color_scheme(ColorScheme::Light).matches(&context));
        assert!(MediaQuery::min_width(600.0).matches(&context));
        assert!(!MediaQuery::max_width(600.0).matches(&context));
    }
}
