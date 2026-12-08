//! Paint values a declaration states and the engine travels between.
//!
//! Each property is one value with one interpolation rule. The declaration states
//! the target; the retained node keeps the current value and which properties are
//! still moving, so a change is diffed once and [`PaintState::advance`] resolves it
//! before paint.

use crate::foundation::geom::{Color, Corners, Point};
use crate::foundation::id::Id;
use crate::reactive::anim::{AnimSpec, AnimStore};
use crate::render::transform::{TransformList, TransformOrigin};

const PROPERTY_COUNT: usize = 14;

/// Box shadows in CSS front-to-back order; clones share the immutable layers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShadowList(
    Option<std::sync::Arc<[crate::tree::ShadowSpec]>>,
    Option<std::sync::Arc<[bool]>>,
);

impl ShadowList {
    pub const NONE: Self = Self(None, None);

    pub fn new(layers: impl IntoIterator<Item = crate::tree::ShadowSpec>) -> Self {
        let layers: Vec<_> = layers.into_iter().collect();
        if layers.is_empty() {
            Self::NONE
        } else {
            Self(Some(layers.into()), None)
        }
    }

    pub fn as_slice(&self) -> &[crate::tree::ShadowSpec] {
        self.0.as_deref().unwrap_or(&[])
    }

    pub(crate) fn map_layers(
        &self,
        mut map: impl FnMut(usize, crate::tree::ShadowSpec) -> crate::tree::ShadowSpec,
    ) -> Self {
        let layers: Vec<_> = self
            .as_slice()
            .iter()
            .enumerate()
            .map(|(index, layer)| map(index, *layer))
            .collect();
        let empty = layers.is_empty();
        Self(
            (!empty).then(|| layers.into()),
            self.1.clone().filter(|_| !empty),
        )
    }

    pub fn with_current_color(
        layers: impl IntoIterator<Item = (crate::tree::ShadowSpec, bool)>,
    ) -> Self {
        let (layers, dependencies): (Vec<_>, Vec<_>) = layers.into_iter().unzip();
        let mut shadows = Self::new(layers.into_iter().zip(&dependencies).map(
            |(mut layer, dependent)| {
                if *dependent {
                    layer.colour = Color::BLACK;
                }
                layer
            },
        ));
        if dependencies.iter().any(|dependent| *dependent) {
            shadows.1 = Some(dependencies.into());
        }
        shadows
    }

    pub fn resolved_layers(
        &self,
        color: Color,
    ) -> impl DoubleEndedIterator<Item = crate::tree::ShadowSpec> + '_ {
        (0..self.as_slice().len()).filter_map(move |index| self.resolved_layer(index, color))
    }

    pub(crate) fn resolved_layer(
        &self,
        index: usize,
        color: Color,
    ) -> Option<crate::tree::ShadowSpec> {
        let mut layer = *self.as_slice().get(index)?;
        if self
            .1
            .as_deref()
            .and_then(|flags| flags.get(index))
            .copied()
            .unwrap_or(false)
        {
            layer.colour = color;
        }
        Some(layer)
    }

    pub(crate) fn resolve(&self, color: Color) -> Self {
        if self.1.is_none() {
            return self.clone();
        }
        Self::new(self.resolved_layers(color))
    }
}

impl From<crate::tree::ShadowSpec> for ShadowList {
    fn from(shadow: crate::tree::ShadowSpec) -> Self {
        Self::new([shadow])
    }
}

/// The values one node's own paint is made of.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintStyle {
    pub opacity: f32,
    pub translate: Point,
    pub scale: f32,
    pub transform: TransformList,
    pub transform_origin: TransformOrigin,
    pub fill: Color,
    pub color: Color,
    pub radius: Corners,
    pub shadows: ShadowList,
    /// The visible stroke width of the node's own box; `None` means it paints no border.
    pub border_width: Option<f32>,
    /// The stroke colour of the node's own box; `None` means no border.
    pub border_color: Option<Color>,
    /// The outer ring width; `None` means no outline.
    pub outline_width: Option<f32>,
    /// The ring colour; `None` means no outline.
    pub outline_color: Option<Color>,
    /// How far the ring sits outside the border box; `None` is zero, the CSS initial.
    pub outline_offset: Option<f32>,
}

impl PaintStyle {
    pub const BASE: Self = Self {
        opacity: 1.0,
        translate: Point::ZERO,
        scale: 1.0,
        transform: TransformList::NONE,
        transform_origin: TransformOrigin::CENTER,
        fill: Color::TRANSPARENT,
        color: Color::BLACK,
        radius: Corners::ZERO,
        shadows: ShadowList::NONE,
        border_width: None,
        border_color: None,
        outline_width: None,
        outline_color: None,
        outline_offset: None,
    };
}

/// The animatable paint values a declaration sets directly, overriding the
/// value derived from the node's parameters. Translate always comes from
/// `Decl::offset`, which layout already folds through the subtree.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PaintDecl {
    pub opacity: Option<f32>,
    pub scale: Option<f32>,
}

impl PaintDecl {
    pub const NONE: Self = Self {
        opacity: None,
        scale: None,
    };
}

/// One transition per property. A property without an entry applies at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintTransitions {
    specs: [Option<AnimSpec>; PROPERTY_COUNT],
}

impl PaintTransitions {
    pub const NONE: Self = Self {
        specs: [None; PROPERTY_COUNT],
    };

    pub fn set(&mut self, property: PaintProperty, spec: AnimSpec) {
        self.specs[property.index()] = Some(spec);
    }

    pub fn get(&self, property: PaintProperty) -> Option<AnimSpec> {
        self.specs[property.index()]
    }

    pub const fn is_empty(&self) -> bool {
        let mut i = 0;
        while i < PROPERTY_COUNT {
            if self.specs[i].is_some() {
                return false;
            }
            i += 1;
        }
        true
    }
}

impl Default for PaintTransitions {
    fn default() -> Self {
        Self::NONE
    }
}

/// One property of [`PaintStyle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintProperty {
    Opacity,
    Translate,
    Scale,
    Fill,
    Radius,
    Shadow,
    Color,
    Transform,
    TransformOrigin,
    BorderWidth,
    BorderColor,
    OutlineWidth,
    OutlineColor,
    OutlineOffset,
}

impl PaintProperty {
    pub const ALL: [Self; PROPERTY_COUNT] = [
        Self::Opacity,
        Self::Translate,
        Self::Scale,
        Self::Fill,
        Self::Radius,
        Self::Color,
        Self::Shadow,
        Self::Transform,
        Self::TransformOrigin,
        Self::BorderWidth,
        Self::BorderColor,
        Self::OutlineWidth,
        Self::OutlineColor,
        Self::OutlineOffset,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Opacity => 0,
            Self::Translate => 1,
            Self::Scale => 2,
            Self::Fill => 3,
            Self::Radius => 4,
            Self::Shadow => 5,
            Self::Color => 6,
            Self::Transform => 7,
            Self::TransformOrigin => 8,
            Self::BorderWidth => 9,
            Self::BorderColor => 10,
            Self::OutlineWidth => 11,
            Self::OutlineColor => 12,
            Self::OutlineOffset => 13,
        }
    }

    /// Stable animation-key salt; never derived from the variant order.
    pub const fn salt(self) -> u64 {
        match self {
            Self::Opacity => 0x9e37_79b9_7f4a_7c15,
            Self::Translate => 0xbf58_476d_1ce4_e5b9,
            Self::Scale => 0x94d0_49bb_1331_11eb,
            Self::Fill => 0x2545_f491_4f6c_dd1d,
            Self::Radius => 0x8f1b_bc65_91a7_5e13,
            Self::Shadow => 0x73a2_5bd9_6e81_f402,
            Self::Color => 0x4d2c_891e_a735_b608,
            Self::Transform => 0x962b_4ae7_b315_c820,
            Self::TransformOrigin => 0x872e_d6c4_39a1_bf50,
            Self::BorderWidth => 0x1f4a_8c63_d0b9_27e5,
            Self::BorderColor => 0xc6a4_a793_ee5d_a36f,
            Self::OutlineWidth => 0x6e27_d1b4_5a3c_9f80,
            Self::OutlineColor => 0xa15f_3c92_7bd4_e608,
            Self::OutlineOffset => 0x2c8b_47d1_9f65_ae03,
        }
    }

    pub fn differs(self, a: &PaintStyle, b: &PaintStyle) -> bool {
        match self {
            Self::Opacity => a.opacity != b.opacity,
            Self::Translate => a.translate != b.translate,
            Self::Scale => a.scale != b.scale,
            Self::Fill => a.fill != b.fill,
            Self::Radius => a.radius != b.radius,
            Self::Shadow => a.shadows != b.shadows,
            Self::Color => a.color != b.color,
            Self::Transform => a.transform != b.transform,
            Self::TransformOrigin => a.transform_origin != b.transform_origin,
            Self::BorderWidth => a.border_width != b.border_width,
            Self::BorderColor => a.border_color != b.border_color,
            Self::OutlineWidth => a.outline_width != b.outline_width,
            Self::OutlineColor => a.outline_color != b.outline_color,
            Self::OutlineOffset => a.outline_offset != b.outline_offset,
        }
    }

    pub fn assign(self, destination: &mut PaintStyle, source: &PaintStyle) {
        match self {
            Self::Opacity => destination.opacity = source.opacity,
            Self::Translate => destination.translate = source.translate,
            Self::Scale => destination.scale = source.scale,
            Self::Fill => destination.fill = source.fill,
            Self::Radius => destination.radius = source.radius,
            Self::Shadow => destination.shadows = source.shadows.clone(),
            Self::Color => destination.color = source.color,
            Self::Transform => destination.transform = source.transform.clone(),
            Self::TransformOrigin => destination.transform_origin = source.transform_origin.clone(),
            Self::BorderWidth => destination.border_width = source.border_width,
            Self::BorderColor => destination.border_color = source.border_color,
            Self::OutlineWidth => destination.outline_width = source.outline_width,
            Self::OutlineColor => destination.outline_color = source.outline_color,
            Self::OutlineOffset => destination.outline_offset = source.outline_offset,
        }
    }

    /// Move `current` toward `target` by one frame.
    pub fn travel(
        self,
        store: &mut AnimStore,
        node: Id,
        current: &mut PaintStyle,
        target: &PaintStyle,
        spec: AnimSpec,
        now: f64,
    ) {
        let key = node.with(self.salt());
        match self {
            Self::Opacity => {
                current.opacity = store.travel(key, current.opacity, target.opacity, spec, now);
            }
            Self::Translate => {
                current.translate = Point::new(
                    store.travel(
                        key.with(0u64),
                        current.translate.x,
                        target.translate.x,
                        spec,
                        now,
                    ),
                    store.travel(
                        key.with(1u64),
                        current.translate.y,
                        target.translate.y,
                        spec,
                        now,
                    ),
                );
            }
            Self::Scale => {
                current.scale = store.travel(key, current.scale, target.scale, spec, now);
            }
            Self::Fill => {
                current.fill = store.travel_colour(key, current.fill, target.fill, spec, now);
            }
            Self::Color => {
                current.color = store.travel_colour(key, current.color, target.color, spec, now);
            }
            Self::Radius => {
                current.radius = Corners {
                    tl: store.travel(
                        key.with(0u64),
                        current.radius.tl,
                        target.radius.tl,
                        spec,
                        now,
                    ),
                    tr: store.travel(
                        key.with(1u64),
                        current.radius.tr,
                        target.radius.tr,
                        spec,
                        now,
                    ),
                    br: store.travel(
                        key.with(2u64),
                        current.radius.br,
                        target.radius.br,
                        spec,
                        now,
                    ),
                    bl: store.travel(
                        key.with(3u64),
                        current.radius.bl,
                        target.radius.bl,
                        spec,
                        now,
                    ),
                    // A curve family cannot blend; it takes the declared one.
                    shape: target.radius.shape,
                };
            }
            Self::Shadow => {
                current.shadows = target.shadows.clone();
            }
            Self::Transform => {
                current.transform = target.transform.clone();
            }
            Self::TransformOrigin => {
                current.transform_origin = target.transform_origin.clone();
            }
            Self::BorderWidth => {
                current.border_width = match (current.border_width, target.border_width) {
                    (Some(from), Some(to)) => Some(store.travel(key, from, to, spec, now)),
                    _ => target.border_width,
                };
            }
            Self::BorderColor => {
                current.border_color = match (current.border_color, target.border_color) {
                    (Some(from), Some(to)) => Some(store.travel_colour(key, from, to, spec, now)),
                    _ => target.border_color,
                };
            }
            Self::OutlineWidth => {
                current.outline_width = match (current.outline_width, target.outline_width) {
                    (Some(from), Some(to)) => Some(store.travel(key, from, to, spec, now)),
                    _ => target.outline_width,
                };
            }
            Self::OutlineColor => {
                current.outline_color = match (current.outline_color, target.outline_color) {
                    (Some(from), Some(to)) => Some(store.travel_colour(key, from, to, spec, now)),
                    _ => target.outline_color,
                };
            }
            Self::OutlineOffset => {
                current.outline_offset = match (current.outline_offset, target.outline_offset) {
                    (Some(from), Some(to)) => Some(store.travel(key, from, to, spec, now)),
                    _ => target.outline_offset,
                };
            }
        }
    }

    /// Drop this property's animation entries for `node`.
    pub fn forget(self, store: &mut AnimStore, node: Id) {
        let key = node.with(self.salt());
        match self {
            Self::Opacity
            | Self::Scale
            | Self::Fill
            | Self::Shadow
            | Self::Color
            | Self::Transform
            | Self::TransformOrigin
            | Self::BorderWidth
            | Self::BorderColor
            | Self::OutlineWidth
            | Self::OutlineColor
            | Self::OutlineOffset => store.forget(key),
            Self::Translate => {
                store.forget(key.with(0u64));
                store.forget(key.with(1u64));
            }
            Self::Radius => {
                store.forget(key.with(0u64));
                store.forget(key.with(1u64));
                store.forget(key.with(2u64));
                store.forget(key.with(3u64));
            }
        }
    }
}

/// The current and declared paint of one node, plus the legs in flight.
#[derive(Clone, Debug)]
pub struct PaintState {
    pub current: PaintStyle,
    pub target: PaintStyle,
    specs: [Option<AnimSpec>; PROPERTY_COUNT],
    owners: [Option<std::rc::Rc<()>>; PROPERTY_COUNT],
    shadow_origin: Option<ShadowList>,
    shadow_progress: f32,
    shadow_expression: Option<ShadowList>,
    restart_shadow: bool,
    transform_start: Option<TransformList>,
    restart_transform: bool,
    origin_start: Option<TransformOrigin>,
    restart_origin: bool,
}

impl PaintState {
    /// A node starts at what its first declaration states.
    pub fn at(style: PaintStyle) -> Self {
        Self {
            current: style.clone(),
            target: style,
            specs: [None; PROPERTY_COUNT],
            owners: Default::default(),
            shadow_origin: None,
            shadow_progress: 1.0,
            shadow_expression: None,
            restart_shadow: false,
            transform_start: None,
            restart_transform: false,
            origin_start: None,
            restart_origin: false,
        }
    }

    pub fn active(&self) -> bool {
        self.specs.iter().any(Option::is_some)
    }

    pub fn spec(&self, property: PaintProperty) -> Option<AnimSpec> {
        self.specs[property.index()]
    }

    pub fn set_spec(&mut self, property: PaintProperty, spec: Option<AnimSpec>) {
        self.owners[property.index()] = None;
        self.specs[property.index()] = spec;
        if property == PaintProperty::Shadow && spec.is_none() {
            self.shadow_origin = None;
            self.shadow_progress = 1.0;
            self.restart_shadow = false;
        }
        if property == PaintProperty::Transform && spec.is_none() {
            self.transform_start = None;
            self.restart_transform = false;
        }
        if property == PaintProperty::TransformOrigin && spec.is_none() {
            self.origin_start = None;
            self.restart_origin = false;
        }
    }

    /// Start or retarget `property` at the current declaration.
    ///
    /// Returns `true` when the pair has no continuous midpoint and the value snapped. The
    /// caller must then drop the property's stored clock, or a later leg can resume from it.
    pub fn retarget(
        &mut self,
        property: PaintProperty,
        target: &PaintStyle,
        spec: AnimSpec,
    ) -> bool {
        self.owners[property.index()] = None;
        if property == PaintProperty::Transform {
            if self
                .current
                .transform
                .interpolate(&target.transform, 0.5)
                .is_none()
            {
                property.assign(&mut self.current, target);
                property.assign(&mut self.target, target);
                self.set_spec(property, None);
                return true;
            }
            self.transform_start = Some(self.current.transform.clone());
            self.restart_transform = true;
        }
        if property == PaintProperty::TransformOrigin {
            self.origin_start = Some(self.current.transform_origin.clone());
            self.restart_origin = true;
        }
        if property == PaintProperty::Shadow {
            if self
                .current
                .shadows
                .as_slice()
                .iter()
                .zip(target.shadows.as_slice())
                .any(|(left, right)| left.inset != right.inset)
            {
                self.current.shadows = target.shadows.clone();
                self.target.shadows = target.shadows.clone();
                self.set_spec(property, None);
                return true;
            }
            self.shadow_origin = Some(
                self.shadow_expression
                    .take()
                    .unwrap_or_else(|| self.current.shadows.clone()),
            );
            self.restart_shadow = true;
        }
        if property == PaintProperty::BorderWidth
            && self.current.border_width.is_some() != target.border_width.is_some()
        {
            // A border appearing or disappearing is a discrete style change; there is no
            // stroke width to interpolate from.
            property.assign(&mut self.current, target);
            property.assign(&mut self.target, target);
            self.set_spec(property, None);
            return true;
        }
        if property == PaintProperty::BorderColor
            && self.current.border_color.is_some() != target.border_color.is_some()
        {
            property.assign(&mut self.current, target);
            property.assign(&mut self.target, target);
            self.set_spec(property, None);
            return true;
        }
        if property == PaintProperty::OutlineWidth
            && self.current.outline_width.is_some() != target.outline_width.is_some()
        {
            // An outline appearing or disappearing has no width to interpolate from.
            property.assign(&mut self.current, target);
            property.assign(&mut self.target, target);
            self.set_spec(property, None);
            return true;
        }
        if property == PaintProperty::OutlineColor
            && self.current.outline_color.is_some() != target.outline_color.is_some()
        {
            property.assign(&mut self.current, target);
            property.assign(&mut self.target, target);
            self.set_spec(property, None);
            return true;
        }
        property.assign(&mut self.target, target);
        self.specs[property.index()] = Some(spec);
        false
    }

    pub(crate) fn claim(&mut self, property: PaintProperty, owner: &std::rc::Rc<()>) {
        if self.spec(property).is_some() && property.differs(&self.current, &self.target) {
            self.owners[property.index()] = Some(std::rc::Rc::clone(owner));
        }
    }

    pub(crate) fn owned_by(&self, owner: &std::rc::Rc<()>) -> bool {
        self.owners
            .iter()
            .flatten()
            .any(|token| std::rc::Rc::ptr_eq(token, owner))
    }

    /// Move every travelling property one step toward its target.
    ///
    /// A property that lands drops its spec and its stored leg, so a settled node
    /// asks for no further frame.
    pub fn advance(&mut self, store: &mut AnimStore, node: Id, now: f64) {
        self.advance_channels(store, node, now);
        self.sample_shadow();
    }

    pub(crate) fn advance_channels(&mut self, store: &mut AnimStore, node: Id, now: f64) {
        let target = self.target.clone();
        for property in PaintProperty::ALL {
            let Some(spec) = self.spec(property) else {
                continue;
            };
            if property == PaintProperty::Transform {
                let key = node.with(property.salt());
                if self.restart_transform {
                    store.forget(key);
                    self.restart_transform = false;
                }
                let progress = store.travel(key, 0.0, 1.0, spec, now);
                let origin = self
                    .transform_start
                    .as_ref()
                    .unwrap_or(&self.current.transform);
                self.current.transform = origin
                    .interpolate(&target.transform, progress)
                    .unwrap_or_else(|| target.transform.clone());
            } else if property == PaintProperty::TransformOrigin {
                let key = node.with(property.salt());
                if self.restart_origin {
                    store.forget(key);
                    self.restart_origin = false;
                }
                let progress = store.travel(key, 0.0, 1.0, spec, now);
                let origin = self
                    .origin_start
                    .as_ref()
                    .unwrap_or(&self.current.transform_origin);
                self.current.transform_origin = origin
                    .interpolate(&target.transform_origin, progress)
                    .unwrap_or_else(|| target.transform_origin.clone());
            } else if property == PaintProperty::Shadow {
                let key = node.with(property.salt());
                if self.restart_shadow {
                    store.forget(key);
                    self.restart_shadow = false;
                }
                let progress = store.travel(key, 0.0, 1.0, spec, now);
                self.shadow_progress = progress;
                if progress >= 1.0 {
                    self.current.shadows = target.shadows.clone();
                }
            } else {
                property.travel(store, node, &mut self.current, &target, spec, now);
            }
            let completed = if property == PaintProperty::Shadow {
                self.shadow_progress >= 1.0
            } else {
                !property.differs(&self.current, &target)
            };
            if completed {
                self.set_spec(property, None);
                property.forget(store, node);
            }
        }
    }

    pub(crate) fn sample_shadow(&mut self) {
        if let Some(origin) = &self.shadow_origin {
            self.current.shadows = interpolate_shadows(
                origin,
                &self.target.shadows,
                self.shadow_progress,
                self.current.color,
            );
        }
    }

    pub(crate) fn resolve_shadow_color(&mut self) {
        self.shadow_expression = Some(self.current.shadows.clone());
        self.current.shadows = self.current.shadows.resolve(self.current.color);
    }

    pub(crate) fn displayed_shadow(&self) -> &ShadowList {
        self.shadow_expression
            .as_ref()
            .unwrap_or(&self.current.shadows)
    }
}

fn interpolate_shadows(
    from: &ShadowList,
    to: &ShadowList,
    progress: f32,
    color: Color,
) -> ShadowList {
    let source = from.as_slice();
    let target = to.as_slice();
    if progress >= 1.0 {
        return to.clone();
    }
    if progress <= 0.0 {
        return from.clone();
    }
    let transparent =
        |inset| crate::tree::ShadowSpec::new(Color::TRANSPARENT, 0.0, 0.0, 0.0, 0.0, inset);
    let mix = |start: f32, end: f32| start + (end - start) * progress;
    ShadowList::with_current_color((0..source.len().max(target.len())).map(|index| {
        let dependent = |list: &ShadowList| {
            list.1
                .as_deref()
                .and_then(|flags| flags.get(index))
                .copied()
                .unwrap_or(false)
        };
        let current_color = dependent(from) && dependent(to);
        let start = from
            .resolved_layer(index, color)
            .unwrap_or_else(|| transparent(target.get(index).is_some_and(|layer| layer.inset)));
        let end = to
            .resolved_layer(index, color)
            .unwrap_or_else(|| transparent(start.inset));
        let alpha = mix(start.colour.a, end.colour.a).clamp(0.0, 1.0);
        let channel = |left, right| {
            if alpha > 0.0 {
                mix(left * start.colour.a, right * end.colour.a) / alpha
            } else {
                0.0
            }
        };
        (
            crate::tree::ShadowSpec::new(
                Color::rgba(
                    channel(start.colour.r, end.colour.r),
                    channel(start.colour.g, end.colour.g),
                    channel(start.colour.b, end.colour.b),
                    alpha,
                ),
                mix(start.dx, end.dx),
                mix(start.dy, end.dy),
                mix(start.blur, end.blur).max(0.0),
                mix(start.spread, end.spread),
                end.inset,
            ),
            current_color,
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms_and_origins_retarget_displayed_values_on_independent_clocks() {
        use crate::layout::Len;
        use crate::render::transform::TransformOperation;

        let destination = PaintStyle {
            transform: TransformList::new([
                TransformOperation::Translate {
                    x: Len::Pct(100.0),
                    y: Len::Px(0.0),
                },
                TransformOperation::Scale { x: 3.0, y: 3.0 },
            ]),
            ..PaintStyle::BASE
        };
        let mut state = PaintState::at(PaintStyle::BASE);
        let mut store = AnimStore::new();
        let node = Id::str("transform-clock");
        let spec = AnimSpec::new(1.0, crate::reactive::anim::Easing::Linear);
        state.retarget(PaintProperty::Transform, &destination, spec);
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.5);
        let halfway = state.current.transform.clone();
        let reference = crate::Rect::new(0.0, 0.0, 100.0, 40.0);
        let origin = crate::render::transform::TransformOrigin::CENTER;
        assert_eq!(
            halfway
                .resolve(reference, &origin)
                .unwrap()
                .apply_point(reference.center())
                .x,
            100.0
        );
        state.retarget(PaintProperty::Transform, &PaintStyle::BASE, spec);
        state.advance(&mut store, node, 0.5);
        assert_eq!(state.current.transform, halfway);
        state.advance(&mut store, node, 1.0);
        assert_eq!(
            state
                .current
                .transform
                .resolve(reference, &origin)
                .unwrap()
                .apply_point(reference.center())
                .x,
            75.0
        );
        state.advance(&mut store, node, 1.5);
        assert_eq!(state.current.transform, TransformList::NONE);
        assert!(!state.active());
        let incompatible = PaintStyle {
            transform: TransformList::new([TransformOperation::Scale { x: 2.0, y: 2.0 }]),
            ..PaintStyle::BASE
        };
        state = PaintState::at(destination);
        state.retarget(PaintProperty::Transform, &incompatible, spec);
        assert_eq!(state.current.transform, incompatible.transform);
        assert!(!state.active());

        let start = PaintStyle {
            transform_origin: TransformOrigin {
                x: Len::Px(0.0),
                y: Len::Px(10.0),
            },
            ..PaintStyle::BASE
        };
        let destination = PaintStyle {
            transform: TransformList::new([TransformOperation::Scale { x: 3.0, y: 3.0 }]),
            transform_origin: TransformOrigin {
                x: Len::Pct(100.0),
                y: Len::Pct(50.0),
            },
            ..PaintStyle::BASE
        };
        state = PaintState::at(start.clone());
        let mut store = AnimStore::new();
        state.retarget(PaintProperty::Transform, &destination, spec);
        state.retarget(
            PaintProperty::TransformOrigin,
            &destination,
            AnimSpec::new(2.0, crate::reactive::anim::Easing::Linear).delayed(0.25),
        );
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.125);
        assert_eq!(state.current.transform_origin, start.transform_origin);
        state.advance(&mut store, node, 0.75);
        let displayed = state.current.transform_origin.clone();
        assert_eq!(displayed.x.resolve(Some(100.0)), Some(25.0));
        assert_eq!(displayed.x.resolve(Some(200.0)), Some(50.0));
        assert_eq!(displayed.y.resolve(Some(40.0)), Some(12.5));
        assert_eq!(
            state
                .current
                .transform
                .resolve(reference, &displayed)
                .unwrap()
                .tx,
            -37.5
        );
        let next = PaintStyle {
            transform_origin: TransformOrigin {
                x: Len::Px(10.0),
                y: Len::Px(0.0),
            },
            ..destination
        };
        state.retarget(PaintProperty::TransformOrigin, &next, spec);
        state.advance(&mut store, node, 0.75);
        assert_eq!(state.current.transform_origin, displayed);
        state.advance(&mut store, node, 1.25);
        assert_eq!(state.current.transform, next.transform);
        assert_eq!(state.spec(PaintProperty::Transform), None);
        assert!(state.active());
        assert_eq!(
            state.current.transform_origin.x.resolve(Some(100.0)),
            Some(17.5)
        );
        assert_eq!(
            state.current.transform_origin.x.resolve(Some(200.0)),
            Some(30.0)
        );
        assert_eq!(
            state.current.transform_origin.y.resolve(Some(40.0)),
            Some(6.25)
        );
        state.advance(&mut store, node, 1.75);
        assert_eq!(state.current.transform_origin, next.transform_origin);
        assert!(!state.active());
    }

    #[test]
    fn shadow_lists_pad_fade_retarget_and_snap_incompatible_sides() {
        let first = crate::tree::ShadowSpec::new(Color::BLACK, 6.0, 6.0, 12.0, 0.0, false);
        let second = crate::tree::ShadowSpec::new(Color::WHITE, -6.0, -6.0, 12.0, 0.0, false);
        let style = PaintStyle {
            shadows: ShadowList::new([first, second]),
            ..PaintStyle::BASE
        };
        let mut state = PaintState::at(PaintStyle::BASE);
        let mut store = AnimStore::new();
        let node = Id::str("shadow-card");
        let spec = AnimSpec::new(1.0, crate::reactive::anim::Easing::Linear);
        state.retarget(PaintProperty::Shadow, &style, spec);
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.5);
        let layers = state.current.shadows.as_slice();
        assert_eq!(layers.len(), 2);
        assert_eq!((layers[0].dx, layers[1].dx), (3.0, -3.0));
        assert_eq!((layers[0].colour.a, layers[1].colour.a), (0.5, 0.5));
        let halfway = state.current.shadows.clone();
        state.retarget(PaintProperty::Shadow, &PaintStyle::BASE, spec);
        state.advance(&mut store, node, 0.5);
        assert_eq!(
            state.current.shadows, halfway,
            "retarget starts from the displayed list"
        );
        state.advance(&mut store, node, 1.0);
        assert_eq!(state.current.shadows.as_slice()[1].colour.a, 0.25);
        state.advance(&mut store, node, 1.5);
        assert_eq!(state.current.shadows, ShadowList::NONE);
        assert!(!state.active());

        let mut state = PaintState::at(style.clone());
        let inset = PaintStyle {
            shadows: ShadowList::new([crate::tree::ShadowSpec {
                inset: true,
                ..first
            }]),
            ..style
        };
        state.retarget(PaintProperty::Shadow, &inset, spec);
        assert_eq!(state.current.shadows, inset.shadows);
        assert!(!state.active(), "inset mismatch cannot interpolate");
    }

    #[test]
    fn a_border_stroke_width_travels_between_two_painted_borders() {
        let mut store = AnimStore::new();
        let node = Id::str("border-width");
        let spec = AnimSpec::new(1.0, crate::reactive::anim::Easing::Linear);
        let start = PaintStyle {
            border_width: Some(2.0),
            ..PaintStyle::BASE
        };
        let end = PaintStyle {
            border_width: Some(6.0),
            ..PaintStyle::BASE
        };
        let mut state = PaintState::at(start);

        state.retarget(PaintProperty::BorderWidth, &end, spec);
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.5);
        assert_eq!(state.current.border_width, Some(4.0));
        state.advance(&mut store, node, 1.0);
        assert_eq!(state.current.border_width, Some(6.0));
        assert!(!state.active());

        state.retarget(PaintProperty::BorderWidth, &PaintStyle::BASE, spec);
        assert_eq!(
            state.current.border_width, None,
            "a disappearing border is a discrete style change"
        );
        assert!(!state.active());
    }

    #[test]
    fn a_border_stroke_colour_travels_between_two_painted_borders() {
        let mut store = AnimStore::new();
        let node = Id::str("border-color");
        let spec = AnimSpec::new(1.0, crate::reactive::anim::Easing::Linear);
        let start = PaintStyle {
            border_width: Some(2.0),
            border_color: Some(Color::from_rgba8(255, 0, 0, 255)),
            ..PaintStyle::BASE
        };
        let end = PaintStyle {
            border_width: Some(2.0),
            border_color: Some(Color::from_rgba8(0, 0, 255, 255)),
            ..PaintStyle::BASE
        };
        let mut state = PaintState::at(start);

        state.retarget(PaintProperty::BorderColor, &end, spec);
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.5);
        let halfway = state.current.border_color.expect("the stroke still paints");
        assert_eq!(halfway.r, 0.5);
        assert_eq!(halfway.b, 0.5);
        state.advance(&mut store, node, 1.0);
        assert_eq!(state.current.border_color, end.border_color);
        assert!(!state.active());

        assert!(
            state.retarget(PaintProperty::BorderColor, &PaintStyle::BASE, spec),
            "removing the stroke colour is a discrete style change"
        );
        PaintProperty::BorderColor.forget(&mut store, node);
        assert_eq!(
            state.current.border_color, None,
            "an absent stroke has no colour endpoint"
        );
        assert!(!state.active());

        let green = PaintStyle {
            border_width: Some(2.0),
            border_color: Some(Color::from_rgba8(0, 255, 0, 255)),
            ..PaintStyle::BASE
        };
        let yellow = PaintStyle {
            border_width: Some(2.0),
            border_color: Some(Color::from_rgba8(255, 255, 0, 255)),
            ..PaintStyle::BASE
        };
        assert!(state.retarget(PaintProperty::BorderColor, &green, spec));
        PaintProperty::BorderColor.forget(&mut store, node);
        state.retarget(PaintProperty::BorderColor, &yellow, spec);
        state.advance(&mut store, node, 3.0);
        assert_eq!(
            state.current.border_color, green.border_color,
            "a later leg starts at the snapped value, not the abandoned clock"
        );
    }

    #[test]
    fn an_outline_stroke_travels_width_and_colour() {
        let mut store = AnimStore::new();
        let node = Id::str("outline");
        let spec = AnimSpec::new(1.0, crate::reactive::anim::Easing::Linear);
        let start = PaintStyle {
            outline_width: Some(2.0),
            outline_color: Some(Color::from_rgba8(255, 0, 0, 255)),
            ..PaintStyle::BASE
        };
        let end = PaintStyle {
            outline_width: Some(6.0),
            outline_color: Some(Color::from_rgba8(0, 0, 255, 255)),
            ..PaintStyle::BASE
        };
        let mut state = PaintState::at(start);

        state.retarget(PaintProperty::OutlineWidth, &end, spec);
        state.retarget(PaintProperty::OutlineColor, &end, spec);
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.5);
        assert_eq!(state.current.outline_width, Some(4.0));
        let halfway = state.current.outline_color.expect("the ring still paints");
        assert_eq!(halfway.r, 0.5);
        assert_eq!(halfway.b, 0.5);
        state.advance(&mut store, node, 1.0);
        assert_eq!(state.current.outline_width, Some(6.0));
        assert_eq!(state.current.outline_color, end.outline_color);
        assert!(!state.active());

        assert!(
            state.retarget(PaintProperty::OutlineWidth, &PaintStyle::BASE, spec),
            "a disappearing outline is a discrete style change"
        );
    }

    #[test]
    fn an_outline_offset_travels_on_its_own_clock() {
        let mut store = AnimStore::new();
        let node = Id::str("outline-offset");
        let spec = AnimSpec::new(1.0, crate::reactive::anim::Easing::Linear);
        let start = PaintStyle {
            outline_width: Some(2.0),
            outline_offset: Some(2.0),
            ..PaintStyle::BASE
        };
        let end = PaintStyle {
            outline_width: Some(2.0),
            outline_offset: Some(10.0),
            ..PaintStyle::BASE
        };
        let mut state = PaintState::at(start);

        state.retarget(PaintProperty::OutlineOffset, &end, spec);
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.5);
        assert_eq!(state.current.outline_offset, Some(6.0));
        state.advance(&mut store, node, 1.0);
        assert_eq!(state.current.outline_offset, Some(10.0));
    }
}
