//! Font-relative length expressions retained for the display walk.
//!
//! The cascade resolves lengths against target font sizes. A font transition can move
//! those sizes after the cascade, so the display walk keeps the expressions that still
//! depend on a font basis. This module is engine plumbing, not an authoring surface.

use std::sync::Arc;

use crate::foundation::geom::Corners;
use crate::layout::transition::LayoutProperty;
use crate::layout::{Calculation, Len};
use crate::render::paint::{PaintProperty, ShadowList};
use crate::render::transform::{TransformList, TransformOperation, TransformOrigin};
use crate::text::TextProperty;

const LAYOUT_COUNT: usize = LayoutProperty::ALL.len();
const TEXT_COUNT: usize = TextProperty::ALL.len();
const PAINT_COUNT: usize = PaintProperty::ALL.len();

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub enum LengthMathOperation {
    Px(f32),
    Percentage(f32),
    Em(f32),
    Rem(f32),
    Add,
    Scale(f32),
    Min,
    Max,
    Clamp,
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct LengthMath(Arc<[LengthMathOperation]>);

impl LengthMath {
    #[doc(hidden)]
    pub fn from_operations(operations: impl Into<Arc<[LengthMathOperation]>>) -> Self {
        Self(operations.into())
    }

    #[doc(hidden)]
    pub fn px(value: f32) -> Self {
        Self(Arc::from([LengthMathOperation::Px(value)]))
    }

    #[doc(hidden)]
    pub fn percentage(value: f32) -> Self {
        Self(Arc::from([LengthMathOperation::Percentage(value)]))
    }

    #[doc(hidden)]
    pub fn em(value: f32) -> Self {
        Self(Arc::from([LengthMathOperation::Em(value)]))
    }

    #[doc(hidden)]
    pub fn rem(value: f32) -> Self {
        Self(Arc::from([LengthMathOperation::Rem(value)]))
    }

    #[doc(hidden)]
    pub fn operations(&self) -> &[LengthMathOperation] {
        &self.0
    }

    /// Whether resolving this expression needs a font basis.
    pub fn uses_font_units(&self) -> bool {
        self.0.iter().any(|operation| {
            matches!(
                operation,
                LengthMathOperation::Em(_) | LengthMathOperation::Rem(_)
            )
        })
    }

    /// Resolve font units and percentage leaves into a layout calculation.
    pub fn compute(&self, font: f32, root: f32) -> Calculation {
        let mut stack = Vec::new();
        for operation in self.0.iter() {
            let value = match operation {
                LengthMathOperation::Px(value) => Calculation::px(*value),
                LengthMathOperation::Percentage(value) => Calculation::percentage(*value),
                LengthMathOperation::Em(value) => Calculation::px(value * font),
                LengthMathOperation::Rem(value) => Calculation::px(value * root),
                LengthMathOperation::Scale(factor) => {
                    let Some(value) = stack.pop() else {
                        return Calculation::px(f32::NAN);
                    };
                    Calculation::scaled(value, *factor)
                }
                LengthMathOperation::Add | LengthMathOperation::Min | LengthMathOperation::Max => {
                    let (Some(right), Some(left)) = (stack.pop(), stack.pop()) else {
                        return Calculation::px(f32::NAN);
                    };
                    match operation {
                        LengthMathOperation::Add => Calculation::plus(left, right),
                        LengthMathOperation::Min => Calculation::minimum(left, right),
                        LengthMathOperation::Max => Calculation::maximum(left, right),
                        _ => unreachable!(),
                    }
                }
                LengthMathOperation::Clamp => {
                    let (Some(upper), Some(value), Some(lower)) =
                        (stack.pop(), stack.pop(), stack.pop())
                    else {
                        return Calculation::px(f32::NAN);
                    };
                    Calculation::clamp(lower, value, upper)
                }
            };
            stack.push(value);
        }
        stack.pop().unwrap_or_else(|| Calculation::px(f32::NAN))
    }

    pub fn resolve(&self, font: f32, root: f32) -> Len {
        match self.0.as_ref() {
            [LengthMathOperation::Px(value)] => Len::Px(*value),
            [LengthMathOperation::Percentage(value)] => Len::Pct(*value),
            [LengthMathOperation::Em(value)] => Len::Px(value * font),
            [LengthMathOperation::Rem(value)] => Len::Px(value * root),
            _ => Len::from(self.compute(font, root)),
        }
    }

    pub fn resolve_value(&self, font: f32, root: f32) -> f32 {
        self.resolve(font, root)
            .resolve(Some(font))
            .unwrap_or(f32::NAN)
    }

    pub fn resolve_nonnegative(&self, font: f32, root: f32) -> f32 {
        self.resolve_value(font, root).max(0.0)
    }
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxSide {
    Left,
    Top,
    Right,
    Bottom,
}

impl BoxSide {
    pub const ALL: [Self; 4] = [Self::Left, Self::Top, Self::Right, Self::Bottom];

    const fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Top => 1,
            Self::Right => 2,
            Self::Bottom => 3,
        }
    }
}

#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelativeEdges {
    pub left: Option<LengthMath>,
    pub top: Option<LengthMath>,
    pub right: Option<LengthMath>,
    pub bottom: Option<LengthMath>,
}

impl RelativeEdges {
    fn any(&self) -> bool {
        self.left.is_some() || self.top.is_some() || self.right.is_some() || self.bottom.is_some()
    }

    fn get(&self, side: BoxSide) -> Option<&LengthMath> {
        match side {
            BoxSide::Left => self.left.as_ref(),
            BoxSide::Top => self.top.as_ref(),
            BoxSide::Right => self.right.as_ref(),
            BoxSide::Bottom => self.bottom.as_ref(),
        }
    }
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub enum RelativeSource {
    One(LengthMath),
    Edges(RelativeEdges),
    Gap(RelativeGap),
    Corners(RelativeCorners),
    Shadows(RelativeShadows),
    Transform(RelativeTransform),
    TransformOrigin(RelativeTransformOrigin),
}

impl RelativeSource {
    pub fn edges(edges: RelativeEdges) -> Option<Self> {
        edges.any().then_some(Self::Edges(edges))
    }

    pub fn corners(corners: RelativeCorners) -> Option<Self> {
        corners.uses_font_units().then_some(Self::Corners(corners))
    }

    pub fn gap(gap: RelativeGap) -> Option<Self> {
        (gap.row.is_some() || gap.column.is_some()).then_some(Self::Gap(gap))
    }

    pub fn shadows(shadows: Option<RelativeShadows>) -> Option<Self> {
        shadows.map(Self::Shadows)
    }
}

#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelativeGap {
    pub row: Option<LengthMath>,
    pub column: Option<LengthMath>,
}

#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelativeCorners {
    pub tl: Option<LengthMath>,
    pub tr: Option<LengthMath>,
    pub br: Option<LengthMath>,
    pub bl: Option<LengthMath>,
}

impl RelativeCorners {
    fn uses_font_units(&self) -> bool {
        [&self.tl, &self.tr, &self.br, &self.bl]
            .into_iter()
            .flatten()
            .any(LengthMath::uses_font_units)
    }

    pub fn resolve(&self, font: f32, root: f32, target: Corners) -> Corners {
        let value = |math: &Option<LengthMath>, target: f32| {
            math.as_ref()
                .map_or(target, |math| math.resolve_nonnegative(font, root))
        };
        Corners {
            tl: value(&self.tl, target.tl),
            tr: value(&self.tr, target.tr),
            br: value(&self.br, target.br),
            bl: value(&self.bl, target.bl),
            shape: target.shape,
        }
    }
}

/// One shadow layer whose axes may still depend on a displayed font size.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelativeShadowLayer {
    pub dx: Option<LengthMath>,
    pub dy: Option<LengthMath>,
    pub blur: Option<LengthMath>,
    pub spread: Option<LengthMath>,
}

impl RelativeShadowLayer {
    fn uses_font_units(&self) -> bool {
        [&self.dx, &self.dy, &self.blur, &self.spread]
            .into_iter()
            .flatten()
            .any(LengthMath::uses_font_units)
    }

    fn resolve(&self, font: f32, root: f32, layer: &mut crate::tree::ShadowSpec) {
        if let Some(math) = &self.dx {
            layer.dx = math.resolve_value(font, root);
        }
        if let Some(math) = &self.dy {
            layer.dy = math.resolve_value(font, root);
        }
        if let Some(math) = &self.blur {
            layer.blur = math.resolve_nonnegative(font, root);
        }
        if let Some(math) = &self.spread {
            layer.spread = math.resolve_value(font, root);
        }
    }
}

/// The full layer order, with per-layer axes that still need a font basis.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelativeShadows(Option<Arc<[Option<RelativeShadowLayer>]>>);

impl RelativeShadows {
    pub fn new(layers: impl IntoIterator<Item = Option<RelativeShadowLayer>>) -> Option<Self> {
        let layers: Vec<_> = layers.into_iter().collect();
        layers
            .iter()
            .flatten()
            .any(RelativeShadowLayer::uses_font_units)
            .then(|| Self(Some(layers.into())))
    }

    pub fn resolve(&self, font: f32, root: f32, target: &ShadowList) -> ShadowList {
        let Some(layers) = &self.0 else {
            return target.clone();
        };
        target.map_layers(|index, mut layer| {
            if let Some(Some(relative)) = layers.get(index) {
                relative.resolve(font, root, &mut layer);
            }
            layer
        })
    }
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub enum RelativeTransformOperation {
    Translate { x: LengthMath, y: LengthMath },
    Scale { x: f32, y: f32 },
    Rotate(f32),
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct RelativeTransform(Arc<[RelativeTransformOperation]>);

impl RelativeTransform {
    pub fn new(operations: impl Into<Arc<[RelativeTransformOperation]>>) -> Self {
        Self(operations.into())
    }

    pub fn uses_font_units(&self) -> bool {
        self.0.iter().any(|operation| match operation {
            RelativeTransformOperation::Translate { x, y } => {
                x.uses_font_units() || y.uses_font_units()
            }
            RelativeTransformOperation::Scale { .. } | RelativeTransformOperation::Rotate(_) => {
                false
            }
        })
    }

    pub fn resolve(&self, font: f32, root: f32) -> TransformList {
        TransformList::new(self.0.iter().map(|operation| match operation {
            RelativeTransformOperation::Translate { x, y } => TransformOperation::Translate {
                x: x.resolve(font, root),
                y: y.resolve(font, root),
            },
            RelativeTransformOperation::Scale { x, y } => {
                TransformOperation::Scale { x: *x, y: *y }
            }
            RelativeTransformOperation::Rotate(radians) => TransformOperation::Rotate(*radians),
        }))
    }
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct RelativeTransformOrigin {
    pub x: LengthMath,
    pub y: LengthMath,
}

impl RelativeTransformOrigin {
    pub fn new(x: LengthMath, y: LengthMath) -> Option<Self> {
        (x.uses_font_units() || y.uses_font_units()).then_some(Self { x, y })
    }

    pub fn resolve(&self, font: f32, root: f32) -> TransformOrigin {
        TransformOrigin {
            x: self.x.resolve(font, root),
            y: self.y.resolve(font, root),
        }
    }
}

/// The local declarations whose meaning still depends on a displayed font size.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelativeLengths {
    layout: [Option<LengthMath>; LAYOUT_COUNT],
    text: [Option<LengthMath>; TEXT_COUNT],
    padding: [Option<LengthMath>; 4],
    margin: [Option<LengthMath>; 4],
    paint: [Option<LengthMath>; PAINT_COUNT],
    radius: Option<RelativeCorners>,
    shadows: Option<RelativeShadows>,
    transform: Option<RelativeTransform>,
    transform_origin: Option<RelativeTransformOrigin>,
}

impl RelativeLengths {
    pub fn is_empty(&self) -> bool {
        self.layout.iter().all(Option::is_none)
            && self.text.iter().all(Option::is_none)
            && self.padding.iter().all(Option::is_none)
            && self.margin.iter().all(Option::is_none)
            && self.paint.iter().all(Option::is_none)
            && self.radius.is_none()
            && self.shadows.is_none()
            && self.transform.is_none()
            && self.transform_origin.is_none()
    }

    pub fn retain_needs(&mut self, needs: super::StyleNeeds) {
        if !needs.contains(super::StyleNeeds::SIZE) {
            for property in [
                LayoutProperty::Width,
                LayoutProperty::Height,
                LayoutProperty::MinWidth,
                LayoutProperty::MinHeight,
                LayoutProperty::MaxWidth,
                LayoutProperty::MaxHeight,
                LayoutProperty::FlexBasis,
            ] {
                self.clear_layout(property);
            }
        }
        if !needs.contains(super::StyleNeeds::PADDING) {
            self.clear_padding();
        }
        if !needs.contains(super::StyleNeeds::MARGIN) {
            self.clear_margin();
        }
        if !needs.contains(super::StyleNeeds::PLACEMENT) {
            for property in [
                LayoutProperty::Left,
                LayoutProperty::Top,
                LayoutProperty::Right,
                LayoutProperty::Bottom,
            ] {
                self.clear_layout(property);
            }
        }
        if !needs.contains(super::StyleNeeds::GAP) {
            self.clear_layout(LayoutProperty::RowGap);
            self.clear_layout(LayoutProperty::ColumnGap);
        }
        if !needs.contains(super::StyleNeeds::BORDER) {
            self.clear_layout(LayoutProperty::BorderWidth);
        }
        if !needs.contains(super::StyleNeeds::TRANSFORM) {
            self.clear_transform();
            self.clear_transform_origin();
        }
        if !needs.contains(super::StyleNeeds::OUTLINE) {
            self.clear_paint(PaintProperty::OutlineWidth);
            self.clear_paint(PaintProperty::OutlineOffset);
        }
        if !needs.contains(super::StyleNeeds::RADIUS) {
            self.clear_radius();
        }
        if !needs.contains(super::StyleNeeds::SHADOW) {
            self.clear_shadows();
        }
    }

    pub fn set_layout(&mut self, property: LayoutProperty, math: LengthMath) {
        self.layout[property.index()] = Some(math);
    }

    pub fn replace_layout(&mut self, property: LayoutProperty, math: Option<LengthMath>) {
        self.layout[property.index()] = math;
    }

    pub fn clear_layout(&mut self, property: LayoutProperty) {
        self.layout[property.index()] = None;
    }

    pub fn set_text(&mut self, property: TextProperty, math: LengthMath) {
        self.text[property.index()] = Some(math);
    }

    pub fn replace_text(&mut self, property: TextProperty, math: Option<LengthMath>) {
        self.text[property.index()] = math;
    }

    pub fn clear_text(&mut self, property: TextProperty) {
        self.text[property.index()] = None;
    }

    pub fn set_padding(&mut self, side: BoxSide, math: LengthMath) {
        self.padding[side.index()] = Some(math);
    }

    pub fn clear_padding(&mut self) {
        self.padding = std::array::from_fn(|_| None);
    }

    pub fn set_margin(&mut self, side: BoxSide, math: LengthMath) {
        self.margin[side.index()] = Some(math);
    }

    pub fn clear_margin(&mut self) {
        self.margin = std::array::from_fn(|_| None);
    }

    pub fn set_paint(&mut self, property: PaintProperty, math: LengthMath) {
        self.paint[property.index()] = Some(math);
    }

    pub fn replace_paint(&mut self, property: PaintProperty, math: Option<LengthMath>) {
        self.paint[property.index()] = math;
    }

    pub fn clear_paint(&mut self, property: PaintProperty) {
        self.paint[property.index()] = None;
    }

    pub fn set_radius(&mut self, radius: Option<RelativeCorners>) {
        self.radius = radius;
    }

    pub fn clear_radius(&mut self) {
        self.radius = None;
    }

    pub fn set_shadows(&mut self, shadows: Option<RelativeShadows>) {
        self.shadows = shadows;
    }

    pub fn clear_shadows(&mut self) {
        self.shadows = None;
    }

    pub fn set_transform(&mut self, transform: Option<RelativeTransform>) {
        self.transform = transform;
    }

    pub fn clear_transform(&mut self) {
        self.transform = None;
    }

    pub fn set_transform_origin(&mut self, origin: Option<RelativeTransformOrigin>) {
        self.transform_origin = origin;
    }

    pub fn clear_transform_origin(&mut self) {
        self.transform_origin = None;
    }

    pub fn set_padding_edges(&mut self, edges: RelativeEdges) {
        self.clear_padding();
        for side in BoxSide::ALL {
            if let Some(math) = edges.get(side) {
                self.set_padding(side, math.clone());
            }
        }
    }

    pub fn replace_padding_edges(&mut self, edges: Option<RelativeEdges>) {
        self.clear_padding();
        if let Some(edges) = edges {
            self.set_padding_edges(edges);
        }
    }

    pub fn set_margin_edges(&mut self, edges: RelativeEdges) {
        self.clear_margin();
        for side in BoxSide::ALL {
            if let Some(math) = edges.get(side) {
                self.set_margin(side, math.clone());
            }
        }
    }

    pub fn replace_margin_edges(&mut self, edges: Option<RelativeEdges>) {
        self.clear_margin();
        if let Some(edges) = edges {
            self.set_margin_edges(edges);
        }
    }

    pub fn replace_inset_edges(&mut self, edges: Option<RelativeEdges>) {
        for property in [
            LayoutProperty::Left,
            LayoutProperty::Top,
            LayoutProperty::Right,
            LayoutProperty::Bottom,
        ] {
            self.clear_layout(property);
        }
        let Some(edges) = edges else {
            return;
        };
        for (property, side) in [
            (LayoutProperty::Left, BoxSide::Left),
            (LayoutProperty::Top, BoxSide::Top),
            (LayoutProperty::Right, BoxSide::Right),
            (LayoutProperty::Bottom, BoxSide::Bottom),
        ] {
            if let Some(math) = edges.get(side) {
                self.set_layout(property, math.clone());
            }
        }
    }

    #[doc(hidden)]
    pub fn layout(&self, property: LayoutProperty) -> Option<&LengthMath> {
        self.layout[property.index()].as_ref()
    }

    #[doc(hidden)]
    pub fn text(&self, property: TextProperty) -> Option<&LengthMath> {
        self.text[property.index()].as_ref()
    }

    #[doc(hidden)]
    pub fn padding(&self, side: BoxSide) -> Option<&LengthMath> {
        self.padding[side.index()].as_ref()
    }

    #[doc(hidden)]
    pub fn margin(&self, side: BoxSide) -> Option<&LengthMath> {
        self.margin[side.index()].as_ref()
    }

    #[doc(hidden)]
    pub fn transform(&self) -> Option<&RelativeTransform> {
        self.transform.as_ref()
    }

    #[doc(hidden)]
    pub fn transform_origin(&self) -> Option<&RelativeTransformOrigin> {
        self.transform_origin.as_ref()
    }

    #[doc(hidden)]
    pub fn paint(&self, property: PaintProperty) -> Option<&LengthMath> {
        self.paint[property.index()].as_ref()
    }

    #[doc(hidden)]
    pub fn radius(&self) -> Option<&RelativeCorners> {
        self.radius.as_ref()
    }

    #[doc(hidden)]
    pub fn shadows(&self) -> Option<&RelativeShadows> {
        self.shadows.as_ref()
    }
}
