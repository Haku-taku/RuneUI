//! Paint values a declaration states and the engine travels between.
//!
//! Each property is one value with one interpolation rule. The declaration states
//! the target; the retained node keeps the current value and which properties are
//! still moving, so a change is diffed once and [`PaintState::advance`] resolves it
//! before paint.

use crate::anim::{AnimSpec, AnimStore};
use crate::geom::{Color, Corners, Point};
use crate::id::Id;

const PROPERTY_COUNT: usize = 5;

/// The values one node's own paint is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintStyle {
    pub opacity: f32,
    pub translate: Point,
    pub scale: f32,
    pub fill: Color,
    pub radius: Corners,
}

impl PaintStyle {
    pub const BASE: Self = Self {
        opacity: 1.0,
        translate: Point::ZERO,
        scale: 1.0,
        fill: Color::TRANSPARENT,
        radius: Corners::ZERO,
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
}

impl PaintProperty {
    pub const ALL: [Self; PROPERTY_COUNT] = [
        Self::Opacity,
        Self::Translate,
        Self::Scale,
        Self::Fill,
        Self::Radius,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Opacity => 0,
            Self::Translate => 1,
            Self::Scale => 2,
            Self::Fill => 3,
            Self::Radius => 4,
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
        }
    }

    pub fn differs(self, a: &PaintStyle, b: &PaintStyle) -> bool {
        match self {
            Self::Opacity => a.opacity != b.opacity,
            Self::Translate => a.translate != b.translate,
            Self::Scale => a.scale != b.scale,
            Self::Fill => a.fill != b.fill,
            Self::Radius => a.radius != b.radius,
        }
    }

    pub fn assign(self, destination: &mut PaintStyle, source: &PaintStyle) {
        match self {
            Self::Opacity => destination.opacity = source.opacity,
            Self::Translate => destination.translate = source.translate,
            Self::Scale => destination.scale = source.scale,
            Self::Fill => destination.fill = source.fill,
            Self::Radius => destination.radius = source.radius,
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
        }
    }

    /// Drop this property's animation entries for `node`.
    pub fn forget(self, store: &mut AnimStore, node: Id) {
        let key = node.with(self.salt());
        match self {
            Self::Opacity | Self::Scale | Self::Fill => store.forget(key),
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
#[derive(Clone, Copy, Debug)]
pub struct PaintState {
    pub current: PaintStyle,
    pub target: PaintStyle,
    specs: [Option<AnimSpec>; PROPERTY_COUNT],
}

impl PaintState {
    /// A node starts at what its first declaration states.
    pub fn at(style: PaintStyle) -> Self {
        Self {
            current: style,
            target: style,
            specs: [None; PROPERTY_COUNT],
        }
    }

    pub fn active(&self) -> bool {
        self.specs.iter().any(Option::is_some)
    }

    pub fn spec(&self, property: PaintProperty) -> Option<AnimSpec> {
        self.specs[property.index()]
    }

    pub fn set_spec(&mut self, property: PaintProperty, spec: Option<AnimSpec>) {
        self.specs[property.index()] = spec;
    }

    /// Start or retarget `property` at the current declaration.
    pub fn retarget(&mut self, property: PaintProperty, target: &PaintStyle, spec: AnimSpec) {
        property.assign(&mut self.target, target);
        self.specs[property.index()] = Some(spec);
    }

    /// Move every travelling property one step toward its target.
    ///
    /// A property that lands drops its spec and its stored leg, so a settled node
    /// asks for no further frame.
    pub fn advance(&mut self, store: &mut AnimStore, node: Id, now: f64) {
        let target = self.target;
        for property in PaintProperty::ALL {
            let Some(spec) = self.spec(property) else {
                continue;
            };
            property.travel(store, node, &mut self.current, &target, spec, now);
            if !property.differs(&self.current, &target) {
                self.set_spec(property, None);
                property.forget(store, node);
            }
        }
    }
}
