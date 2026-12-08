//! A typed property value: a literal, a variable reference, or a cascade keyword.

use ui_core::layout::{AxisSize, Grow, Len};
use ui_core::text::LineHeight;

use crate::symbol::CustomProperty;

pub mod specified;

macro_rules! specified_value_from {
    ($source:ty => $target:ty) => {
        impl From<$source> for Value<$target> {
            fn from(value: $source) -> Self {
                Self::Literal(value.into())
            }
        }
    };
}
specified_value_from!(f32 => specified::LengthPercentage);
specified_value_from!(f32 => specified::Length);
specified_value_from!(Len => specified::LengthPercentage);
specified_value_from!(SizeValue => specified::Size);
specified_value_from!(f32 => specified::Gap);
specified_value_from!(crate::property::GapValue => specified::Gap);
specified_value_from!(f32 => specified::LineHeight);
specified_value_from!(ui_core::text::LineHeight => specified::LineHeight);
specified_value_from!(ui_core::layout::LenInsets => specified::Insets);
specified_value_from!(ui_core::Insets => specified::Insets);
specified_value_from!(ui_core::Corners => specified::Corners);
specified_value_from!(crate::property::BoxShadow => specified::BoxShadow);
specified_value_from!(crate::property::ShadowLayer => specified::BoxShadow);
specified_value_from!(ui_core::render::transform::TransformList => specified::TransformList);
specified_value_from!(ui_core::render::transform::TransformOrigin => specified::TransformOrigin);

/// A CSS colour that may depend on the element's own text colour at used-value time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ColorValue {
    Absolute(ui_core::Color),
    #[default]
    CurrentColor,
}

impl ColorValue {
    pub fn resolve(self, current: ui_core::Color) -> ui_core::Color {
        match self {
            Self::Absolute(colour) => colour,
            Self::CurrentColor => current,
        }
    }
}

impl From<ui_core::Color> for ColorValue {
    fn from(colour: ui_core::Color) -> Self {
        Self::Absolute(colour)
    }
}

impl From<ui_core::Color> for Value<ColorValue> {
    fn from(colour: ui_core::Color) -> Self {
        Self::Literal(colour.into())
    }
}

/// What `width` and `height` accept: a definite length, intrinsic sizing, or
/// the container's choice.
#[derive(Clone, Debug, PartialEq)]
pub enum SizeValue {
    Auto,
    FitContent,
    Length(Len),
}

impl SizeValue {
    /// The engine's per-axis demand. `auto` defers to the container; `fit-content`
    /// hugs the measured content, the same sizing a builder's `hug` states.
    pub fn axis(&self) -> AxisSize {
        match self {
            Self::Auto => AxisSize::auto(),
            Self::FitContent => AxisSize::hug(0.0, 0.0),
            Self::Length(len) => AxisSize::sized(len.clone()),
        }
    }
}

impl From<Len> for SizeValue {
    fn from(len: Len) -> Self {
        Self::Length(len)
    }
}

/// What `flex-grow` accepts: no share or a weight.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum GrowValue {
    #[default]
    Never,
    Weight(f32),
}

impl GrowValue {
    /// A zero basis makes equal weights split the space equally, the way
    /// `flex: 1 1 0` does; any other basis grows on top of it.
    pub fn grow(self, zero_basis: bool) -> Grow {
        match self {
            Self::Never => Grow::No,
            Self::Weight(value) if value > 0.0 && zero_basis => Grow::Split(value),
            Self::Weight(value) if value > 0.0 => Grow::Flex(value),
            Self::Weight(_) => Grow::No,
        }
    }
}

impl From<f32> for GrowValue {
    fn from(value: f32) -> Self {
        if value <= 0.0 {
            Self::Never
        } else {
            Self::Weight(value)
        }
    }
}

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

/// A pixel inset is the common authoring form of a padding length.
impl From<ui_core::Insets> for Value<ui_core::layout::LenInsets> {
    fn from(value: ui_core::Insets) -> Self {
        Self::Literal(value.into())
    }
}

/// A bare number is the CSS `<number>` form of `line-height`, not a pixel length.
impl From<f32> for Value<LineHeight> {
    fn from(value: f32) -> Self {
        Self::Literal(LineHeight::Factor(value))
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
