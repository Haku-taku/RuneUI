//! Typed custom properties and the resolution of `var()` against them.

use ui_core::foundation::collections::FastMap;
use ui_core::foundation::geom::{Color, Corners, Insets};
use ui_design::{CommonColor, CommonMetric};
use ui_style::Style;

use crate::property::{AlignItems, AlignSelf, BackgroundImage, BoxShadow, GapValue, PointerEvents};
use crate::symbol::CustomProperty;
use crate::transition::{TransitionEasings, TransitionProperties, TransitionTimes};
use crate::value::Value;

/// One typed value a custom property can hold.
///
/// v1 variables are typed rather than token streams, so a variable's kind decides
/// which properties can read it. `Length` is in logical pixels; `Number` is the
/// unitless form `opacity` takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Token {
    Colour(Color),
    Length(f32),
    Number(f32),
}

/// A property value type a typed variable can supply.
pub trait VariableValue: Clone {
    fn from_token(token: Token) -> Option<Self>;
}

impl VariableValue for Color {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Colour(colour) => Some(colour),
            _ => None,
        }
    }
}

impl VariableValue for crate::value::ColorValue {
    fn from_token(token: Token) -> Option<Self> {
        Color::from_token(token).map(Self::Absolute)
    }
}

impl VariableValue for f32 {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Number(number) => Some(number),
            _ => None,
        }
    }
}

impl VariableValue for i32 {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Number(value)
                if value.fract() == 0.0 && value >= i32::MIN as f32 && value <= i32::MAX as f32 =>
            {
                Some(value as i32)
            }
            _ => None,
        }
    }
}

impl VariableValue for Corners {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(length) => Some(Corners::all(length)),
            _ => None,
        }
    }
}

impl VariableValue for Insets {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(length) => Some(Insets::all(length)),
            _ => None,
        }
    }
}

impl VariableValue for ui_core::layout::LenInsets {
    /// A variable carries one length, so it feeds every edge as that pixel value.
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(length) => Some(ui_core::layout::LenInsets::all(length)),
            _ => None,
        }
    }
}

impl VariableValue for crate::value::SizeValue {
    /// A length token is a definite size; `auto` and `fit-content` have no token form.
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(length) => Some(Self::Length(ui_core::layout::Len::Px(length))),
            _ => None,
        }
    }
}

impl VariableValue for ui_core::layout::Len {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(length) => Some(Self::Px(length)),
            _ => None,
        }
    }
}

impl VariableValue for ui_core::layout::BoxSizing {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::layout::transition::InterpolateSize {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::layout::Position {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::CursorShape {
    /// Cursor keywords have no typed token form in v1, so a `var()` here falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for PointerEvents {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for crate::property::BorderStyle {
    /// Border style keywords have no typed token form in v1, so a `var()` falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for BoxShadow {
    /// A shadow is a compound value; no scalar token can supply one in v1.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for BackgroundImage {
    /// A gradient is a compound value; no scalar token can supply one in v1.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::DecorationLines {
    /// Decoration keywords have no typed token form in v1, so a `var()` falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::TextDecorationStyle {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for crate::property::OverflowValue {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::input::scroll::OverscrollBehavior {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for crate::property::ScrollBehaviorValue {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for AlignItems {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for AlignSelf {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::layout::JustifyContent {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for GapValue {
    /// One length token states both axes, the same way the shorthand does.
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(length) => Some(Self::all(length)),
            _ => None,
        }
    }
}

impl VariableValue for crate::property::FontVariantValue {
    /// The shorthand has no typed token form in v1, so a `var()` falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::Weight {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Number(value) if (1.0..=1000.0).contains(&value) => {
                Some(ui_core::text::Weight(value.round() as u16))
            }
            _ => None,
        }
    }
}

impl VariableValue for ui_core::text::LineHeight {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Number(value) if value >= 0.0 => Some(Self::Factor(value)),
            Token::Length(value) if value >= 0.0 => Some(Self::Px(value)),
            _ => None,
        }
    }
}

impl VariableValue for ui_core::text::FontStyle {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::FontKerning {
    /// Kerning keywords have no typed token form in v1, so a `var()` falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::FontVariantLigatures {
    /// Variant keywords have no typed token form in v1, so a `var()` falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::FontVariantCaps {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::FontVariantNumeric {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::FontVariantEastAsian {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::FontVariantPosition {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::GenericFamily {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::Variations {
    /// Axis lists have no typed token form in v1, so a `var()` falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::Features {
    /// Feature lists have no typed token form in v1, so a `var()` falls back.
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::TextAlign {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::LineLimit {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::WhiteSpace {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for ui_core::text::OverflowWrap {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for crate::value::GrowValue {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Number(value) => Some(Self::from(value as f32)),
            _ => None,
        }
    }
}

/// Transition lists have no typed token form; a `var()` here takes its fallback.
impl VariableValue for TransitionProperties {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for TransitionTimes {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for TransitionEasings {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

/// The typed variables visible to one resolution.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VariableSet {
    tokens: FastMap<CustomProperty, Token>,
}

impl VariableSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, property: impl Into<CustomProperty>, token: Token) {
        self.tokens.insert(property.into(), token);
    }

    /// Chainable form for constructing a set in one expression.
    pub fn with(mut self, property: impl Into<CustomProperty>, token: Token) -> Self {
        self.set(property, token);
        self
    }

    pub fn token(&self, property: CustomProperty) -> Option<Token> {
        self.tokens.get(&property).copied()
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Fill names this set does not state from `lower`; names it states keep their value.
    pub fn merge_under(&mut self, lower: &Self) {
        for (property, token) in &lower.tokens {
            self.tokens.entry(*property).or_insert(*token);
        }
    }

    /// The standard variables a style pack exposes: one per common colour role and
    /// per common metric.
    ///
    /// This is the boundary where token names are hashed; build the set once per
    /// resolved style, not per frame.
    pub fn from_style(style: &Style) -> Self {
        let mut set = Self::new();
        for role in CommonColor::ALL {
            if let Some(resolved) = style.colour(role).value() {
                set.set(colour_variable(role), Token::Colour(resolved.value));
            }
        }
        for metric in CommonMetric::ALL {
            if let Some(resolved) = style.metric(metric).value() {
                set.set(metric_variable(metric), Token::Length(resolved.value));
            }
        }
        set
    }
}

/// `--accent`, `--on-accent`: the standard custom property for a common colour role.
pub fn colour_variable(role: CommonColor) -> CustomProperty {
    named(role.name())
}

/// `--radius`, `--stroke-width`: the standard custom property for a common metric.
pub fn metric_variable(metric: CommonMetric) -> CustomProperty {
    named(metric.name())
}

fn named(name: &str) -> CustomProperty {
    let mut text = String::with_capacity(name.len() + 2);
    text.push_str("--");
    for character in name.chars() {
        text.push(if character == '_' { '-' } else { character });
    }
    CustomProperty::of(&text)
}

/// Resolve one value. `parent` is the parent's computed value for the same property.
///
/// A variable that is absent or holds the wrong kind takes the fallback, then the
/// property's initial value; the wrong kind never silently coerces.
pub(crate) fn resolve<T: VariableValue>(
    value: &Value<T>,
    initial: T,
    inherited: bool,
    parent: Option<&T>,
    variables: &VariableSet,
) -> T {
    match value {
        Value::Literal(value) => value.clone(),
        Value::Var(property, fallback) => {
            if let Some(value) = variables.token(*property).and_then(T::from_token) {
                return value;
            }
            match fallback {
                Some(fallback) => resolve(fallback, initial, inherited, parent, variables),
                None => initial,
            }
        }
        Value::Inherit => parent.cloned().unwrap_or(initial),
        Value::Initial => initial,
        Value::Unset if inherited => parent.cloned().unwrap_or(initial),
        Value::Unset => initial,
    }
}

/// Whether `resolve` would hand back the parent's value rather than one this element states.
///
/// A `var()` whose token is absent is not a parent reference even when its fallback is:
/// the fallback is resolved on its own.
pub(crate) fn takes_parent<T: VariableValue>(
    value: &Value<T>,
    inherited: bool,
    variables: &VariableSet,
) -> bool {
    match value {
        Value::Inherit => true,
        Value::Unset => inherited,
        Value::Var(property, fallback) => {
            if variables.token(*property).and_then(T::from_token).is_some() {
                return false;
            }
            fallback
                .as_deref()
                .is_some_and(|fallback| takes_parent(fallback, inherited, variables))
        }
        Value::Literal(_) | Value::Initial => false,
    }
}

#[cfg(test)]
mod tests {
    use ui_core::Color;

    use super::{Token, VariableSet};
    use crate::symbol::CustomProperty;

    #[test]
    fn a_nearer_variable_set_overrides_only_the_names_it_states() {
        let accent = CustomProperty::str("--accent");
        let surface = CustomProperty::str("--surface");
        let red = Token::Colour(Color::rgb(1.0, 0.0, 0.0));
        let blue = Token::Colour(Color::rgb(0.0, 0.0, 1.0));
        let green = Token::Colour(Color::rgb(0.0, 1.0, 0.0));
        let mut near = VariableSet::new().with(accent, green);
        let far = VariableSet::new().with(accent, red).with(surface, blue);

        near.merge_under(&far);

        assert_eq!(near.token(accent), Some(green));
        assert_eq!(
            near.token(surface),
            Some(blue),
            "the outer name survives where the nearer set states nothing"
        );
    }
}
