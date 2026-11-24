//! A typed property value: a literal, a variable reference, or a cascade keyword.

use crate::symbol::CustomProperty;

/// The value form every authored property accepts.
///
/// `Inherit`, `Initial` and `Unset` are CSS's explicit keywords, not the property's
/// default inheritance: `Inherit` takes the parent's value even for a box property.
#[derive(Clone, Debug, PartialEq)]
pub enum Value<T> {
    Literal(T),
    Var(CustomProperty, Option<Box<Value<T>>>),
    Inherit,
    Initial,
    Unset,
}

impl<T> From<T> for Value<T> {
    fn from(value: T) -> Self {
        Self::Literal(value)
    }
}

/// A reference to a typed custom property, resolved by the property's value type.
pub fn var<T>(property: impl Into<CustomProperty>) -> Value<T> {
    Value::Var(property.into(), None)
}

/// A reference whose fallback applies when the variable is absent or holds the wrong
/// kind. A fallback may itself be another `var()`.
pub fn var_or<T>(property: impl Into<CustomProperty>, fallback: impl Into<Value<T>>) -> Value<T> {
    Value::Var(property.into(), Some(Box::new(fallback.into())))
}
