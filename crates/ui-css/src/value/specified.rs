use std::sync::Arc;

use ui_core::layout::{Len, LenInsets};
use ui_core::style::{
    LengthMath, RelativeCorners, RelativeEdges, RelativeGap, RelativeShadowLayer, RelativeShadows,
    RelativeSource, RelativeTransform, RelativeTransformOperation, RelativeTransformOrigin,
};

use crate::value::Value;
use crate::variable::{Token, VariableValue};

pub use ui_core::style::{LengthMath as Math, LengthMathOperation as Operation};

#[derive(Clone, Debug, PartialEq)]
/// An authored box length, retaining font units and percentage dependence.
pub enum LengthPercentage {
    Auto,
    Px(f32),
    Pct(f32),
    Em(f32),
    Rem(f32),
    Calc(Math),
}

impl LengthPercentage {
    pub(crate) fn operations(&self) -> Vec<Operation> {
        match self {
            Self::Px(value) => vec![Operation::Px(*value)],
            Self::Pct(value) => vec![Operation::Percentage(*value)],
            Self::Em(value) => vec![Operation::Em(*value)],
            Self::Rem(value) => vec![Operation::Rem(*value)],
            Self::Calc(value) => value.operations().to_vec(),
            Self::Auto => vec![Operation::Px(f32::NAN)],
        }
    }

    fn combine(self, other: Self, operation: Operation) -> Self {
        let mut operations = self.operations();
        operations.extend(other.operations());
        operations.push(operation);
        Self::Calc(Math::from_operations(operations))
    }

    pub fn plus(self, other: Self) -> Self {
        self.combine(other, Operation::Add)
    }
    pub fn minimum(self, other: Self) -> Self {
        self.combine(other, Operation::Min)
    }
    pub fn maximum(self, other: Self) -> Self {
        self.combine(other, Operation::Max)
    }
    pub fn scaled(self, factor: f32) -> Self {
        let mut operations = self.operations();
        operations.push(Operation::Scale(factor));
        Self::Calc(Math::from_operations(operations))
    }
    pub fn clamp(lower: Self, preferred: Self, upper: Self) -> Self {
        let mut operations = lower.operations();
        operations.extend(preferred.operations());
        operations.extend(upper.operations());
        operations.push(Operation::Clamp);
        Self::Calc(Math::from_operations(operations))
    }

    pub(crate) fn compute(&self, font: f32, root: f32) -> Len {
        match self {
            Self::Auto => Len::Auto,
            Self::Px(value) => Len::Px(*value),
            Self::Pct(value) => Len::Pct(*value),
            Self::Em(value) => Len::Px(value * font),
            Self::Rem(value) => Len::Px(value * root),
            Self::Calc(value) => Len::from(value.compute(font, root)),
        }
    }

    fn relative_source(&self) -> Option<LengthMath> {
        match self {
            Self::Em(value) => Some(LengthMath::em(*value)),
            Self::Rem(value) => Some(LengthMath::rem(*value)),
            Self::Calc(value) if value.uses_font_units() => Some(value.clone()),
            _ => None,
        }
    }

    fn math(&self) -> LengthMath {
        LengthMath::from_operations(self.operations())
    }
}

impl From<Len> for LengthPercentage {
    fn from(value: Len) -> Self {
        match value {
            Len::Auto => Self::Auto,
            Len::Px(value) => Self::Px(value),
            Len::Pct(value) => Self::Pct(value),
            Len::Calc(value) => {
                use ui_core::layout::calculation::CalculationOperation as Computed;
                let operations: Vec<_> = value
                    .operations()
                    .iter()
                    .map(|operation| match operation {
                        Computed::Px(value) => Operation::Px(*value),
                        Computed::Percentage(value) => Operation::Percentage(*value),
                        Computed::Add => Operation::Add,
                        Computed::Scale(value) => Operation::Scale(*value),
                        Computed::Min => Operation::Min,
                        Computed::Max => Operation::Max,
                        Computed::Clamp => Operation::Clamp,
                    })
                    .collect();
                Self::Calc(Math::from_operations(operations))
            }
        }
    }
}

impl From<f32> for LengthPercentage {
    fn from(value: f32) -> Self {
        Self::Px(value)
    }
}

#[derive(Clone, Debug, PartialEq)]
/// An authored length without auto or percentage dependence.
pub struct Length(LengthPercentage);

impl Length {
    pub const fn px(value: f32) -> Self {
        Self(LengthPercentage::Px(value))
    }
    pub const fn em(value: f32) -> Self {
        Self(LengthPercentage::Em(value))
    }
    pub const fn rem(value: f32) -> Self {
        Self(LengthPercentage::Rem(value))
    }
    pub fn as_length_percentage(&self) -> &LengthPercentage {
        &self.0
    }
}

impl TryFrom<LengthPercentage> for Length {
    type Error = ();
    fn try_from(value: LengthPercentage) -> Result<Self, Self::Error> {
        if matches!(value, LengthPercentage::Auto)
            || value
                .operations()
                .iter()
                .any(|operation| matches!(operation, Operation::Percentage(_)))
        {
            return Err(());
        }
        Ok(Self(value))
    }
}

impl From<f32> for Length {
    fn from(value: f32) -> Self {
        Self::px(value)
    }
}

/// The `gap` shorthand before computed-value resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub row: Length,
    pub column: Length,
}

impl Gap {
    pub fn new(row: impl Into<Length>, column: impl Into<Length>) -> Self {
        Self {
            row: row.into(),
            column: column.into(),
        }
    }

    pub fn all(value: impl Into<Length>) -> Self {
        let value = value.into();
        Self {
            row: value.clone(),
            column: value,
        }
    }

    fn relative(&self) -> RelativeGap {
        RelativeGap {
            row: self.row.as_length_percentage().relative_source(),
            column: self.column.as_length_percentage().relative_source(),
        }
    }
}

impl From<f32> for Gap {
    fn from(value: f32) -> Self {
        Self::all(Length::px(value))
    }
}

impl From<crate::property::GapValue> for Gap {
    fn from(value: crate::property::GapValue) -> Self {
        Self::new(Length::px(value.row), Length::px(value.column))
    }
}

/// `line-height` before computed-value resolution.
#[derive(Clone, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Factor(f32),
    Length(LengthPercentage),
}

impl From<f32> for LineHeight {
    fn from(value: f32) -> Self {
        Self::Factor(value.max(0.0))
    }
}

impl From<ui_core::text::LineHeight> for LineHeight {
    fn from(value: ui_core::text::LineHeight) -> Self {
        match value {
            ui_core::text::LineHeight::Normal => Self::Normal,
            ui_core::text::LineHeight::Factor(value) => Self::Factor(value),
            ui_core::text::LineHeight::Px(value) => Self::Length(LengthPercentage::Px(value)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
/// An authored axis size with intrinsic sizing keywords.
pub enum Size {
    Auto,
    FitContent,
    Length(LengthPercentage),
}

impl From<crate::value::SizeValue> for Size {
    fn from(value: crate::value::SizeValue) -> Self {
        match value {
            crate::value::SizeValue::Auto => Self::Auto,
            crate::value::SizeValue::FitContent => Self::FitContent,
            crate::value::SizeValue::Length(value) => Self::Length(value.into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
/// Authored edges for padding, margin and positioning shorthands.
pub struct Insets {
    pub left: LengthPercentage,
    pub top: LengthPercentage,
    pub right: LengthPercentage,
    pub bottom: LengthPercentage,
}

impl Insets {
    pub fn all(value: f32) -> Self {
        LenInsets::all(value).into()
    }
    pub const fn new(
        left: LengthPercentage,
        top: LengthPercentage,
        right: LengthPercentage,
        bottom: LengthPercentage,
    ) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

impl From<LenInsets> for Insets {
    fn from(value: LenInsets) -> Self {
        Self::new(
            value.left.into(),
            value.top.into(),
            value.right.into(),
            value.bottom.into(),
        )
    }
}

impl From<ui_core::Insets> for Insets {
    fn from(value: ui_core::Insets) -> Self {
        LenInsets::from(value).into()
    }
}

/// Authored corner radii before computed-value resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct Corners {
    pub tl: Length,
    pub tr: Length,
    pub br: Length,
    pub bl: Length,
}

impl Corners {
    pub fn all(value: Length) -> Self {
        Self {
            tl: value.clone(),
            tr: value.clone(),
            br: value.clone(),
            bl: value,
        }
    }

    fn math(&self) -> RelativeCorners {
        RelativeCorners {
            tl: Some(self.tl.as_length_percentage().math()),
            tr: Some(self.tr.as_length_percentage().math()),
            br: Some(self.br.as_length_percentage().math()),
            bl: Some(self.bl.as_length_percentage().math()),
        }
    }
}

impl From<f32> for Corners {
    fn from(value: f32) -> Self {
        Self::all(Length::px(value))
    }
}

impl From<ui_core::Corners> for Corners {
    fn from(value: ui_core::Corners) -> Self {
        Self {
            tl: Length::px(value.tl),
            tr: Length::px(value.tr),
            br: Length::px(value.br),
            bl: Length::px(value.bl),
        }
    }
}

/// One authored `box-shadow` layer; offsets and blur retain font units.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowLayer {
    pub dx: Length,
    pub dy: Length,
    pub blur: Length,
    pub spread: Length,
    pub colour: Option<ui_core::Color>,
    pub inset: bool,
}

impl ShadowLayer {
    /// A layer offset by `(dx, dy)` with no spread, in the current colour.
    pub fn new(dx: impl Into<Length>, dy: impl Into<Length>, blur: impl Into<Length>) -> Self {
        Self {
            dx: dx.into(),
            dy: dy.into(),
            blur: blur.into(),
            spread: Length::px(0.0),
            colour: None,
            inset: false,
        }
    }

    pub fn spread(mut self, spread: impl Into<Length>) -> Self {
        self.spread = spread.into();
        self
    }

    pub fn colour(mut self, colour: ui_core::Color) -> Self {
        self.colour = Some(colour);
        self
    }

    pub fn inset(mut self) -> Self {
        self.inset = true;
        self
    }

    fn resolve(length: &Length, font: f32, root: f32) -> f32 {
        length
            .as_length_percentage()
            .compute(font, root)
            .resolve(None)
            .unwrap_or(f32::NAN)
    }

    fn compute(&self, font: f32, root: f32) -> crate::property::ShadowLayer {
        crate::property::ShadowLayer {
            dx: Self::resolve(&self.dx, font, root),
            dy: Self::resolve(&self.dy, font, root),
            blur: Self::resolve(&self.blur, font, root).max(0.0),
            spread: Self::resolve(&self.spread, font, root),
            colour: self.colour,
            inset: self.inset,
        }
    }

    fn relative(&self) -> Option<RelativeShadowLayer> {
        let dx = self.dx.as_length_percentage().relative_source();
        let dy = self.dy.as_length_percentage().relative_source();
        let blur = self.blur.as_length_percentage().relative_source();
        let spread = self.spread.as_length_percentage().relative_source();
        (dx.is_some() || dy.is_some() || blur.is_some() || spread.is_some()).then_some(
            RelativeShadowLayer {
                dx,
                dy,
                blur,
                spread,
            },
        )
    }
}

/// A `box-shadow` value, in CSS front-to-back order.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum BoxShadow {
    #[default]
    None,
    Shadow(ShadowLayer),
    Layers(Vec<ShadowLayer>),
}

impl BoxShadow {
    pub fn layers(&self) -> &[ShadowLayer] {
        match self {
            Self::None => &[],
            Self::Shadow(layer) => std::slice::from_ref(layer),
            Self::Layers(layers) => layers,
        }
    }

    fn relative(&self) -> Option<RelativeShadows> {
        RelativeShadows::new(self.layers().iter().map(ShadowLayer::relative))
    }
}

impl From<ShadowLayer> for BoxShadow {
    fn from(layer: ShadowLayer) -> Self {
        Self::Shadow(layer)
    }
}

impl From<ShadowLayer> for Value<BoxShadow> {
    fn from(layer: ShadowLayer) -> Self {
        Self::Literal(layer.into())
    }
}

impl From<crate::property::ShadowLayer> for ShadowLayer {
    fn from(value: crate::property::ShadowLayer) -> Self {
        Self {
            dx: Length::px(value.dx),
            dy: Length::px(value.dy),
            blur: Length::px(value.blur),
            spread: Length::px(value.spread),
            colour: value.colour,
            inset: value.inset,
        }
    }
}

impl From<crate::property::BoxShadow> for BoxShadow {
    fn from(value: crate::property::BoxShadow) -> Self {
        match value {
            crate::property::BoxShadow::None => Self::None,
            crate::property::BoxShadow::Shadow(layer) => Self::Shadow(layer.into()),
            crate::property::BoxShadow::Layers(layers) => {
                Self::Layers(layers.into_iter().map(Into::into).collect())
            }
        }
    }
}

impl From<crate::property::ShadowLayer> for BoxShadow {
    fn from(layer: crate::property::ShadowLayer) -> Self {
        Self::Shadow(layer.into())
    }
}

/// Font-relative transform operands before computed-value resolution.
#[derive(Clone, Debug, PartialEq)]
pub enum TransformOperation {
    Translate {
        x: LengthPercentage,
        y: LengthPercentage,
    },
    Scale {
        x: f32,
        y: f32,
    },
    Rotate(Angle),
}

/// An angle as written, kept in its authored unit until it computes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Angle {
    pub value: f32,
    pub unit: AngleUnit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AngleUnit {
    Degrees,
    Radians,
    Gradians,
    Turns,
}

impl Angle {
    pub fn radians(self) -> f32 {
        match self.unit {
            AngleUnit::Degrees => self.value.to_radians(),
            AngleUnit::Radians => self.value,
            AngleUnit::Gradians => self.value * core::f32::consts::PI / 200.0,
            AngleUnit::Turns => self.value * core::f32::consts::TAU,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransformList(Option<Arc<[TransformOperation]>>);

impl TransformList {
    pub fn new(operations: impl IntoIterator<Item = TransformOperation>) -> Self {
        let operations: Vec<_> = operations.into_iter().collect();
        Self((!operations.is_empty()).then(|| operations.into()))
    }

    pub fn operations(&self) -> &[TransformOperation] {
        self.0.as_deref().unwrap_or(&[])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransformOrigin {
    pub x: LengthPercentage,
    pub y: LengthPercentage,
}

impl Default for TransformOrigin {
    fn default() -> Self {
        Self {
            x: LengthPercentage::Pct(50.0),
            y: LengthPercentage::Pct(50.0),
        }
    }
}

impl From<ui_core::render::transform::TransformList> for TransformList {
    fn from(value: ui_core::render::transform::TransformList) -> Self {
        use ui_core::render::transform::TransformOperation as Computed;
        Self::new(value.operations().iter().map(|operation| match operation {
            Computed::Translate { x, y } => TransformOperation::Translate {
                x: x.clone().into(),
                y: y.clone().into(),
            },
            Computed::Scale { x, y } => TransformOperation::Scale { x: *x, y: *y },
            Computed::Rotate(radians) => TransformOperation::Rotate(Angle {
                value: *radians,
                unit: AngleUnit::Radians,
            }),
        }))
    }
}

impl From<ui_core::render::transform::TransformOrigin> for TransformOrigin {
    fn from(value: ui_core::render::transform::TransformOrigin) -> Self {
        Self {
            x: value.x.into(),
            y: value.y.into(),
        }
    }
}

impl VariableValue for TransformList {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl VariableValue for TransformOrigin {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

impl Compute<ui_core::render::transform::TransformList> for TransformList {
    fn compute_value(&self, font: f32, root: f32) -> ui_core::render::transform::TransformList {
        use ui_core::render::transform::TransformOperation as Computed;
        ui_core::render::transform::TransformList::new(self.operations().iter().map(|operation| {
            match operation {
                TransformOperation::Translate { x, y } => Computed::Translate {
                    x: x.compute(font, root),
                    y: y.compute(font, root),
                },
                TransformOperation::Scale { x, y } => Computed::Scale { x: *x, y: *y },
                TransformOperation::Rotate(angle) => Computed::Rotate(angle.radians()),
            }
        }))
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        let relative = RelativeTransform::new(
            self.operations()
                .iter()
                .map(|operation| match operation {
                    TransformOperation::Translate { x, y } => {
                        RelativeTransformOperation::Translate {
                            x: x.math(),
                            y: y.math(),
                        }
                    }
                    TransformOperation::Scale { x, y } => {
                        RelativeTransformOperation::Scale { x: *x, y: *y }
                    }
                    TransformOperation::Rotate(angle) => {
                        RelativeTransformOperation::Rotate(angle.radians())
                    }
                })
                .collect::<Vec<_>>(),
        );
        relative
            .uses_font_units()
            .then_some(RelativeSource::Transform(relative))
    }
}

impl Compute<ui_core::render::transform::TransformOrigin> for TransformOrigin {
    fn compute_value(&self, font: f32, root: f32) -> ui_core::render::transform::TransformOrigin {
        ui_core::render::transform::TransformOrigin {
            x: self.x.compute(font, root),
            y: self.y.compute(font, root),
        }
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        RelativeTransformOrigin::new(self.x.math(), self.y.math())
            .map(RelativeSource::TransformOrigin)
    }
}

impl VariableValue for LengthPercentage {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(value) => Some(Self::Px(value)),
            _ => None,
        }
    }
}
impl VariableValue for Length {
    fn from_token(token: Token) -> Option<Self> {
        LengthPercentage::from_token(token).and_then(|value| value.try_into().ok())
    }
}
impl VariableValue for Size {
    fn from_token(token: Token) -> Option<Self> {
        LengthPercentage::from_token(token).map(Self::Length)
    }
}
impl VariableValue for Insets {
    fn from_token(token: Token) -> Option<Self> {
        LenInsets::from_token(token).map(Into::into)
    }
}
impl VariableValue for Corners {
    fn from_token(token: Token) -> Option<Self> {
        ui_core::Corners::from_token(token).map(Into::into)
    }
}
impl VariableValue for Gap {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Length(value) => Some(Self::all(Length::px(value))),
            _ => None,
        }
    }
}
impl VariableValue for LineHeight {
    fn from_token(token: Token) -> Option<Self> {
        match token {
            Token::Number(value) if value >= 0.0 => Some(Self::Factor(value)),
            Token::Length(value) if value >= 0.0 => Some(Self::Length(LengthPercentage::Px(value))),
            _ => None,
        }
    }
}
impl VariableValue for BoxShadow {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}
impl VariableValue for crate::property::AspectRatio {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}
impl VariableValue for crate::property::Visibility {
    fn from_token(_: Token) -> Option<Self> {
        None
    }
}

pub(crate) trait Compute<T>: VariableValue {
    fn compute_value(&self, font: f32, root: f32) -> T;

    fn relative_source(&self) -> Option<RelativeSource> {
        None
    }
}

impl Compute<ui_core::text::Family> for ui_core::text::GenericFamily {
    fn compute_value(&self, _font: f32, _root: f32) -> ui_core::text::Family {
        ui_core::text::Family::Generic(*self)
    }
}
impl<T: VariableValue> Compute<T> for T {
    fn compute_value(&self, _: f32, _: f32) -> T {
        self.clone()
    }
}
impl Compute<Len> for LengthPercentage {
    fn compute_value(&self, font: f32, root: f32) -> Len {
        self.compute(font, root)
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        self.relative_source().map(RelativeSource::One)
    }
}
impl Compute<f32> for LengthPercentage {
    fn compute_value(&self, font: f32, root: f32) -> f32 {
        self.compute(font, root)
            .resolve(Some(font))
            .unwrap_or(f32::NAN)
            .max(0.0)
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        self.relative_source().map(RelativeSource::One)
    }
}
impl Compute<f32> for Length {
    fn compute_value(&self, font: f32, root: f32) -> f32 {
        self.0.compute(font, root).resolve(None).unwrap_or(f32::NAN)
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        self.0.relative_source().map(RelativeSource::One)
    }
}
impl Compute<crate::value::SizeValue> for Size {
    fn compute_value(&self, font: f32, root: f32) -> crate::value::SizeValue {
        match self {
            Self::Auto => crate::value::SizeValue::Auto,
            Self::FitContent => crate::value::SizeValue::FitContent,
            Self::Length(value) => crate::value::SizeValue::Length(value.compute(font, root)),
        }
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        match self {
            Self::Length(value) => value.relative_source().map(RelativeSource::One),
            Self::Auto | Self::FitContent => None,
        }
    }
}
impl Compute<LenInsets> for Insets {
    fn compute_value(&self, font: f32, root: f32) -> LenInsets {
        LenInsets::new(
            self.left.compute(font, root),
            self.top.compute(font, root),
            self.right.compute(font, root),
            self.bottom.compute(font, root),
        )
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        RelativeSource::edges(RelativeEdges {
            left: self.left.relative_source(),
            top: self.top.relative_source(),
            right: self.right.relative_source(),
            bottom: self.bottom.relative_source(),
        })
    }
}

impl Compute<ui_core::Corners> for Corners {
    fn compute_value(&self, font: f32, root: f32) -> ui_core::Corners {
        ui_core::Corners {
            tl: self.tl.compute_value(font, root),
            tr: self.tr.compute_value(font, root),
            br: self.br.compute_value(font, root),
            bl: self.bl.compute_value(font, root),
            shape: ui_core::CornerShape::ROUND,
        }
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        RelativeSource::corners(self.math())
    }
}

impl Compute<crate::property::BoxShadow> for BoxShadow {
    fn compute_value(&self, font: f32, root: f32) -> crate::property::BoxShadow {
        match self {
            Self::None => crate::property::BoxShadow::None,
            Self::Shadow(layer) => crate::property::BoxShadow::Shadow(layer.compute(font, root)),
            Self::Layers(layers) => crate::property::BoxShadow::Layers(
                layers
                    .iter()
                    .map(|layer| layer.compute(font, root))
                    .collect(),
            ),
        }
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        RelativeSource::shadows(self.relative())
    }
}

impl Compute<crate::property::GapValue> for Gap {
    fn compute_value(&self, font: f32, root: f32) -> crate::property::GapValue {
        crate::property::GapValue {
            row: self.row.as_length_percentage().compute_value(font, root),
            column: self.column.as_length_percentage().compute_value(font, root),
        }
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        RelativeSource::gap(self.relative())
    }
}

impl Compute<ui_core::text::LineHeight> for LineHeight {
    fn compute_value(&self, font: f32, root: f32) -> ui_core::text::LineHeight {
        match self {
            Self::Normal => ui_core::text::LineHeight::Normal,
            Self::Factor(value) => ui_core::text::LineHeight::Factor(value.max(0.0)),
            Self::Length(LengthPercentage::Auto) => ui_core::text::LineHeight::Normal,
            Self::Length(length) => ui_core::text::LineHeight::Px(length.compute_value(font, root)),
        }
    }

    fn relative_source(&self) -> Option<RelativeSource> {
        match self {
            Self::Length(LengthPercentage::Auto) => None,
            Self::Length(length) => {
                let math = length.math();
                let relative = math.uses_font_units()
                    || math
                        .operations()
                        .iter()
                        .any(|operation| matches!(operation, Operation::Percentage(_)));
                relative.then_some(RelativeSource::One(math))
            }
            Self::Normal | Self::Factor(_) => None,
        }
    }
}
