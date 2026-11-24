//! Typed custom properties and the resolution of `var()` against them.

use ui_core::collections::FastMap;
use ui_core::geom::{Color, Corners, Insets};
use ui_design::{CommonColor, CommonMetric};
use ui_style::Style;

use crate::property::PointerEvents;
use crate::symbol::CustomProperty;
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

impl VariableValue for f32 {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Number(number) => Some(number),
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
