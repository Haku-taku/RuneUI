//! Layout values a declaration states and the engine travels between.
//!
//! Layout transitions are a third channel beside paint and text. The value a
//! declaration states is the target; a retained node keeps the displayed value
//! and the legs still moving. Advancing this state marks layout dirty before the
//! next solve, so the parent and siblings see the interpolated box size.

use crate::foundation::geom::Insets;
use crate::foundation::id::Id;
use crate::layout::engine::LayoutInput;
use crate::layout::{AxisSize, BoxModel, Grow, Len, LenInsets, Placement, SizeClass, Sizing};
use crate::reactive::anim::{AnimSpec, AnimStore};

const PROPERTY_COUNT: usize = 18;

/// Whether a definite size may transition to or from a content sizing keyword.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InterpolateSize {
    #[default]
    NumericOnly,
    AllowKeywords,
}

/// One animatable layout property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutProperty {
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    Padding,
    Margin,
    FlexBasis,
    BorderWidth,
    Top,
    Right,
    Bottom,
    Left,
    RowGap,
    ColumnGap,
    FlexGrow,
    FlexShrink,
}

impl LayoutProperty {
    pub const ALL: [Self; PROPERTY_COUNT] = [
        Self::Width,
        Self::Height,
        Self::MinWidth,
        Self::MinHeight,
        Self::MaxWidth,
        Self::MaxHeight,
        Self::Padding,
        Self::Margin,
        Self::FlexBasis,
        Self::BorderWidth,
        Self::Top,
        Self::Right,
        Self::Bottom,
        Self::Left,
        Self::RowGap,
        Self::ColumnGap,
        Self::FlexGrow,
        Self::FlexShrink,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Width => 0,
            Self::Height => 1,
            Self::MinWidth => 2,
            Self::MinHeight => 3,
            Self::MaxWidth => 4,
            Self::MaxHeight => 5,
            Self::Padding => 6,
            Self::Margin => 7,
            Self::FlexBasis => 8,
            Self::BorderWidth => 9,
            Self::Top => 10,
            Self::Right => 11,
            Self::Bottom => 12,
            Self::Left => 13,
            Self::RowGap => 14,
            Self::ColumnGap => 15,
            Self::FlexGrow => 16,
            Self::FlexShrink => 17,
        }
    }

    /// Stable animation-key salt; never derived from the variant order.
    pub const fn salt(self) -> u64 {
        match self {
            Self::Width => 0x7a1c_4e93_b602_8d51,
            Self::Height => 0x8b2d_5fa4_c713_9e62,
            Self::MinWidth => 0x9c3e_60b5_d824_af73,
            Self::MinHeight => 0xad4f_71c6_e935_b084,
            Self::MaxWidth => 0xbe50_82d7_fa46_c195,
            Self::MaxHeight => 0xcf61_93e8_0b57_d2a6,
            Self::Padding => 0xd072_a4f9_1c68_e3b7,
            Self::Margin => 0xe183_b50a_2d79_f4c8,
            Self::FlexBasis => 0xf294_c61b_3e8a_05d9,
            Self::BorderWidth => 0x03a5_d72c_4f9b_16ea,
            Self::Top => 0x14b6_e83d_50ac_27fb,
            Self::Right => 0x25c7_f94e_61bd_380c,
            Self::Bottom => 0x36d8_0a5f_72ce_491d,
            Self::Left => 0x47e9_1b60_83df_5a2e,
            Self::RowGap => 0x58fa_2c71_94e0_6b3f,
            Self::ColumnGap => 0x690b_3d82_a5f1_7c50,
            Self::FlexGrow => 0x7a1c_4e93_b602_8d61,
            Self::FlexShrink => 0x8b2d_5fa4_c713_9e72,
        }
    }

    pub fn differs(self, a: &LayoutValues, b: &LayoutValues) -> bool {
        match self {
            Self::Width => axis_demand_differs(&a.width, &b.width),
            Self::Height => axis_demand_differs(&a.height, &b.height),
            Self::MinWidth => {
                a.min_width != b.min_width || a.min_width_stated != b.min_width_stated
            }
            Self::MinHeight => {
                a.min_height != b.min_height || a.min_height_stated != b.min_height_stated
            }
            Self::MaxWidth => a.max_width != b.max_width,
            Self::MaxHeight => a.max_height != b.max_height,
            Self::Padding => a.padding != b.padding,
            Self::Margin => a.margin != b.margin,
            Self::FlexBasis => a.flex_basis != b.flex_basis,
            Self::BorderWidth => a.border != b.border,
            Self::Top => a.inset.top != b.inset.top,
            Self::Right => a.inset.right != b.inset.right,
            Self::Bottom => a.inset.bottom != b.inset.bottom,
            Self::Left => a.inset.left != b.inset.left,
            Self::RowGap => a.row_gap != b.row_gap,
            Self::ColumnGap => a.column_gap != b.column_gap,
            Self::FlexGrow => a.flex_grow != b.flex_grow,
            Self::FlexShrink => a.flex_shrink != b.flex_shrink,
        }
    }

    pub fn assign(self, destination: &mut LayoutValues, source: &LayoutValues) {
        match self {
            Self::Width => assign_axis_demand(&mut destination.width, &source.width),
            Self::Height => assign_axis_demand(&mut destination.height, &source.height),
            Self::MinWidth => {
                destination.min_width = source.min_width.clone();
                destination.min_width_stated = source.min_width_stated;
            }
            Self::MinHeight => {
                destination.min_height = source.min_height.clone();
                destination.min_height_stated = source.min_height_stated;
            }
            Self::MaxWidth => destination.max_width = source.max_width.clone(),
            Self::MaxHeight => destination.max_height = source.max_height.clone(),
            Self::Padding => destination.padding = source.padding.clone(),
            Self::Margin => destination.margin = source.margin.clone(),
            Self::FlexBasis => destination.flex_basis = source.flex_basis.clone(),
            Self::BorderWidth => destination.border = source.border,
            Self::Top => destination.inset.top = source.inset.top.clone(),
            Self::Right => destination.inset.right = source.inset.right.clone(),
            Self::Bottom => destination.inset.bottom = source.inset.bottom.clone(),
            Self::Left => destination.inset.left = source.inset.left.clone(),
            Self::RowGap => destination.row_gap = source.row_gap,
            Self::ColumnGap => destination.column_gap = source.column_gap,
            Self::FlexGrow => destination.flex_grow = source.flex_grow,
            Self::FlexShrink => destination.flex_shrink = source.flex_shrink,
        }
    }

    /// Move one property toward its target; returns whether it still travels.
    fn travel(
        self,
        store: &mut AnimStore,
        node: Id,
        current: &mut LayoutValues,
        target: &LayoutValues,
        spec: AnimSpec,
        now: f64,
    ) -> bool {
        let key = node.with(self.salt());
        let progress = store.travel(key, 0.0, 1.0, spec, now);
        match self {
            Self::Width => {
                let Some(value) = interpolate_axis(&current.width, &target.width, progress) else {
                    self.assign(current, target);
                    return false;
                };
                current.width = value;
            }
            Self::Height => {
                let Some(value) = interpolate_axis(&current.height, &target.height, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.height = value;
            }
            Self::MinWidth => {
                let Some(value) = interpolate_len(&current.min_width, &target.min_width, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.min_width = value;
                current.min_width_stated = target.min_width_stated;
            }
            Self::MinHeight => {
                let Some(value) =
                    interpolate_len(&current.min_height, &target.min_height, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.min_height = value;
                current.min_height_stated = target.min_height_stated;
            }
            Self::MaxWidth => {
                let Some(value) = interpolate_len(&current.max_width, &target.max_width, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.max_width = value;
            }
            Self::MaxHeight => {
                let Some(value) =
                    interpolate_len(&current.max_height, &target.max_height, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.max_height = value;
            }
            Self::Padding => {
                let Some(value) = interpolate_insets(&current.padding, &target.padding, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.padding = value;
            }
            Self::Margin => {
                let Some(value) = interpolate_insets(&current.margin, &target.margin, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.margin = value;
            }
            Self::FlexBasis => {
                let Some(value) = interpolate_flex_basis(
                    current.flex_basis.as_ref(),
                    target.flex_basis.as_ref(),
                    progress,
                ) else {
                    self.assign(current, target);
                    return false;
                };
                current.flex_basis = Some(value);
            }
            Self::BorderWidth => {
                current.border = interpolate_insets_f32(current.border, target.border, progress);
            }
            Self::Top => {
                let Some(value) = interpolate_len(&current.inset.top, &target.inset.top, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.inset.top = value;
            }
            Self::Right => {
                let Some(value) =
                    interpolate_len(&current.inset.right, &target.inset.right, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.inset.right = value;
            }
            Self::Bottom => {
                let Some(value) =
                    interpolate_len(&current.inset.bottom, &target.inset.bottom, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.inset.bottom = value;
            }
            Self::Left => {
                let Some(value) =
                    interpolate_len(&current.inset.left, &target.inset.left, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.inset.left = value;
            }
            Self::RowGap => {
                current.row_gap =
                    crate::foundation::geom::lerp(current.row_gap, target.row_gap, progress);
            }
            Self::ColumnGap => {
                current.column_gap =
                    crate::foundation::geom::lerp(current.column_gap, target.column_gap, progress);
            }
            Self::FlexGrow => {
                let Some(value) = interpolate_grow(&current.flex_grow, &target.flex_grow, progress)
                else {
                    self.assign(current, target);
                    return false;
                };
                current.flex_grow = value;
            }
            Self::FlexShrink => {
                current.flex_shrink = crate::foundation::geom::lerp(
                    current.flex_shrink,
                    target.flex_shrink,
                    progress,
                );
            }
        }
        progress < 1.0
    }

    /// Drop this property's animation entry for `node`.
    pub fn forget(self, store: &mut AnimStore, node: Id) {
        store.forget(node.with(self.salt()));
    }
}

/// The animatable layout values one node declares.
///
/// `width` and `height` carry the axis demand a declaration states; their
/// min/max bounds live in the four separate bound properties, so changing a
/// bound does not look like a change to the preferred size.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutValues {
    pub width: AxisSize,
    pub height: AxisSize,
    pub min_width: Len,
    pub min_width_stated: bool,
    pub min_height: Len,
    pub min_height_stated: bool,
    pub max_width: Len,
    pub max_height: Len,
    pub padding: LenInsets,
    pub margin: LenInsets,
    pub border: Insets,
    pub inset: LenInsets,
    pub row_gap: f32,
    pub column_gap: f32,
    pub flex_basis: Option<Len>,
    pub flex_grow: Grow,
    pub flex_shrink: f32,
}

impl Default for LayoutValues {
    fn default() -> Self {
        Self {
            width: AxisSize::auto(),
            height: AxisSize::auto(),
            min_width: Len::Px(0.0),
            min_width_stated: false,
            min_height: Len::Px(0.0),
            min_height_stated: false,
            max_width: Len::Auto,
            max_height: Len::Auto,
            padding: LenInsets::ZERO,
            margin: LenInsets::ZERO,
            border: Insets::ZERO,
            inset: LenInsets::AUTO,
            row_gap: 0.0,
            column_gap: 0.0,
            flex_basis: None,
            flex_grow: Grow::No,
            flex_shrink: 1.0,
        }
    }
}

/// The declared facts a layout animation reads.
pub(crate) struct LayoutParts<'a> {
    pub size: &'a SizeClass,
    pub box_model: &'a BoxModel,
    pub placement: &'a Placement,
    pub flex_basis: Option<&'a Len>,
    pub flex_grow: Grow,
    pub flex_shrink: Option<f32>,
    pub row_gap: f32,
    pub column_gap: f32,
}

impl LayoutValues {
    /// Read the animatable subset of a resolved layout declaration.
    pub(crate) fn from_parts(parts: LayoutParts<'_>) -> Self {
        Self {
            width: parts.size.width.clone(),
            height: parts.size.height.clone(),
            min_width: parts.size.width.min.clone(),
            min_width_stated: parts.size.width.min_stated,
            min_height: parts.size.height.min.clone(),
            min_height_stated: parts.size.height.min_stated,
            max_width: parts.size.width.max.clone(),
            max_height: parts.size.height.max.clone(),
            padding: parts.box_model.padding.clone(),
            margin: parts.box_model.margin.clone(),
            border: parts.box_model.border,
            inset: parts.placement.inset.clone(),
            row_gap: parts.row_gap,
            column_gap: parts.column_gap,
            flex_basis: parts.flex_basis.cloned(),
            flex_grow: parts.flex_grow,
            flex_shrink: parts.flex_shrink.unwrap_or(1.0),
        }
    }

    /// Write the displayed values into the next layout input.
    ///
    /// The preferred size and its bounds are applied separately: a declaration
    /// can animate width while min-width and max-width stay put.
    pub(crate) fn apply_to_input(&self, input: &mut LayoutInput) {
        apply_axis(
            &mut input.size_class.width,
            &self.width,
            &self.min_width,
            self.min_width_stated,
            &self.max_width,
        );
        apply_axis(
            &mut input.size_class.height,
            &self.height,
            &self.min_height,
            self.min_height_stated,
            &self.max_height,
        );
        input.declared_size = input.size_class.clone();
        input.box_model.padding = self.padding.clone();
        input.box_model.margin = self.margin.clone();
        input.box_model.border = self.border;
        input.placement.inset = self.inset.clone();
        input.row_gap = self.row_gap;
        input.column_gap = self.column_gap;
        input.flex_basis = self.flex_basis.clone();
        input.style_grow_x = self.flex_grow;
        input.style_grow_y = self.flex_grow;
        input.flex_shrink = Some(self.flex_shrink);
    }
}

/// One transition per layout property. A property without an entry applies at once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutTransitions {
    specs: [Option<AnimSpec>; PROPERTY_COUNT],
}

impl LayoutTransitions {
    pub const NONE: Self = Self {
        specs: [None; PROPERTY_COUNT],
    };

    pub fn set(&mut self, property: LayoutProperty, spec: AnimSpec) {
        self.specs[property.index()] = Some(spec);
    }

    pub fn get(&self, property: LayoutProperty) -> Option<AnimSpec> {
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

/// The displayed and declared layout values of one retained node, plus its legs.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutAnimState {
    pub current: LayoutValues,
    pub target: LayoutValues,
    specs: [Option<AnimSpec>; PROPERTY_COUNT],
    owners: [Option<std::rc::Rc<()>>; PROPERTY_COUNT],
    /// A leg was retargeted and must start a fresh clock from `current`.
    restart: [bool; PROPERTY_COUNT],
    origin: Option<Box<LayoutValues>>,
    initialized: bool,
    intrinsic_height: Option<f32>,
}

impl Default for LayoutAnimState {
    fn default() -> Self {
        Self {
            current: LayoutValues::default(),
            target: LayoutValues::default(),
            specs: [None; PROPERTY_COUNT],
            owners: Default::default(),
            restart: [false; PROPERTY_COUNT],
            origin: None,
            initialized: false,
            intrinsic_height: None,
        }
    }
}

impl LayoutAnimState {
    /// A node starts at what its first declaration states.
    pub fn at(values: LayoutValues) -> Self {
        Self {
            current: values.clone(),
            target: values,
            specs: [None; PROPERTY_COUNT],
            owners: Default::default(),
            restart: [false; PROPERTY_COUNT],
            origin: None,
            initialized: true,
            intrinsic_height: None,
        }
    }

    pub fn active(&self) -> bool {
        self.specs.iter().any(Option::is_some)
    }

    pub fn spec(&self, property: LayoutProperty) -> Option<AnimSpec> {
        self.specs[property.index()]
    }

    pub fn set_spec(&mut self, property: LayoutProperty, spec: Option<AnimSpec>) {
        self.owners[property.index()] = None;
        if spec.is_none() {
            self.restart[property.index()] = false;
            if property == LayoutProperty::Height {
                self.intrinsic_height = None;
            }
        }
        self.specs[property.index()] = spec;
        if !self.active() {
            self.origin = None;
        }
    }

    /// Start or retarget `property` at the current declaration.
    pub fn retarget(&mut self, property: LayoutProperty, target: &LayoutValues, spec: AnimSpec) {
        self.owners[property.index()] = None;
        if !self.initialized {
            self.current = target.clone();
            self.target = target.clone();
            self.initialized = true;
            return;
        }
        if !property.differs(&self.current, target) {
            property.assign(&mut self.target, target);
            self.set_spec(property, None);
            return;
        }
        if !property_interpolable(property, &self.current, target) {
            property.assign(&mut self.current, target);
            property.assign(&mut self.target, target);
            self.set_spec(property, None);
            return;
        }
        if only_min_stated_differs(property, &self.current, target) {
            // The length is unchanged; only the "was this bound stated" flag moved, so
            // there is nothing visual to travel.
            self.snap(property, target);
            return;
        }
        property.assign(&mut self.target, target);
        self.set_spec(property, Some(spec));
        let origin = self
            .origin
            .get_or_insert_with(|| Box::new(self.current.clone()));
        property.assign(origin, &self.current);
        // The store keys a leg by `(node, property)` and its target is always the same
        // normalized end, so an in-flight retarget would otherwise keep the old clock.
        self.restart[property.index()] = true;
    }

    pub(crate) fn retarget_height(
        &mut self,
        target: &LayoutValues,
        spec: AnimSpec,
        interpolation: InterpolateSize,
        displayed: f32,
        content: f32,
    ) {
        let keyword = |axis: &AxisSize| matches!(axis.sizing, Sizing::Auto);
        let length = |axis: &AxisSize| matches!(axis.sizing, Sizing::Definite(Len::Px(_)));
        let compatible = (keyword(&self.target.height) && length(&target.height))
            || (length(&self.current.height) && keyword(&target.height));
        if interpolation != InterpolateSize::AllowKeywords || !compatible {
            self.intrinsic_height = None;
            self.retarget(LayoutProperty::Height, target, spec);
            return;
        }
        let endpoint = if keyword(&target.height) {
            content
        } else {
            target.height.hint
        };
        self.current.height = AxisSize::sized(Len::Px(displayed));
        let mut resolved = target.clone();
        resolved.height = AxisSize::sized(Len::Px(endpoint));
        self.retarget(LayoutProperty::Height, &resolved, spec);
        self.target.height = target.height.clone();
        self.intrinsic_height = (keyword(&target.height)
            && self.spec(LayoutProperty::Height).is_some())
        .then_some(endpoint);
        if self.spec(LayoutProperty::Height).is_none() {
            self.current.height = target.height.clone();
        }
    }

    pub(crate) fn refresh_intrinsic_height(&mut self, height: f32) -> bool {
        let Some(previous) = self.intrinsic_height else {
            return false;
        };
        let Some(spec) = self.spec(LayoutProperty::Height) else {
            return false;
        };
        if (previous - height).abs() < 0.01 {
            return false;
        }
        let declared = self.target.height.clone();
        let mut resolved = self.target.clone();
        resolved.height = AxisSize::sized(Len::Px(height));
        self.retarget(LayoutProperty::Height, &resolved, spec);
        self.target.height = declared.clone();
        self.intrinsic_height = self.spec(LayoutProperty::Height).map(|_| height);
        if self.spec(LayoutProperty::Height).is_none() {
            self.current.height = declared;
        }
        true
    }

    /// Let `property` land on the declaration at once.
    pub fn snap(&mut self, property: LayoutProperty, target: &LayoutValues) {
        if property == LayoutProperty::Height {
            self.intrinsic_height = None;
        }
        property.assign(&mut self.current, target);
        property.assign(&mut self.target, target);
        self.set_spec(property, None);
        self.initialized = true;
    }

    pub(crate) fn claim(&mut self, property: LayoutProperty, owner: &std::rc::Rc<()>) {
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
    /// A property that lands drops its spec and stored leg, so a settled node
    /// asks for no further layout frame.
    pub fn advance(&mut self, store: &mut AnimStore, node: Id, now: f64) -> bool {
        let mut target = self.target.clone();
        if let Some(height) = self.intrinsic_height {
            target.height = AxisSize::sized(Len::Px(height));
        }
        for property in LayoutProperty::ALL {
            let Some(spec) = self.spec(property) else {
                continue;
            };
            let index = property.index();
            if self.restart[index] {
                self.restart[index] = false;
                property.forget(store, node);
            }
            if let Some(origin) = &self.origin {
                property.assign(&mut self.current, origin);
            }
            if !property.travel(store, node, &mut self.current, &target, spec, now) {
                if property == LayoutProperty::Height && self.intrinsic_height.take().is_some() {
                    self.current.height = self.target.height.clone();
                }
                self.set_spec(property, None);
                property.forget(store, node);
            }
        }
        self.active()
    }

    /// Write the displayed values into the next layout input.
    ///
    pub(crate) fn apply(&self, input: &mut LayoutInput) {
        if self.initialized && (self.active() || self.current != self.target) {
            self.current.apply_to_input(input);
        }
    }

    pub(crate) fn displayed_inset<'a>(&'a self, declared: &'a LenInsets) -> &'a LenInsets {
        if self.initialized && (self.active() || self.current != self.target) {
            &self.current.inset
        } else {
            declared
        }
    }
}

fn axis_demand_differs(a: &AxisSize, b: &AxisSize) -> bool {
    a.sizing != b.sizing || a.hint != b.hint
}

fn assign_axis_demand(destination: &mut AxisSize, source: &AxisSize) {
    destination.sizing = source.sizing.clone();
    destination.hint = source.hint;
}

fn apply_axis(axis: &mut AxisSize, demand: &AxisSize, min: &Len, min_stated: bool, max: &Len) {
    assign_axis_demand(axis, demand);
    axis.min = min.clone();
    axis.min_stated = min_stated;
    axis.max = max.clone();
}

fn property_interpolable(
    property: LayoutProperty,
    current: &LayoutValues,
    target: &LayoutValues,
) -> bool {
    match property {
        LayoutProperty::Width => interpolate_axis(&current.width, &target.width, 0.5).is_some(),
        LayoutProperty::Height => interpolate_axis(&current.height, &target.height, 0.5).is_some(),
        LayoutProperty::MinWidth => {
            interpolate_len(&current.min_width, &target.min_width, 0.5).is_some()
        }
        LayoutProperty::MinHeight => {
            interpolate_len(&current.min_height, &target.min_height, 0.5).is_some()
        }
        LayoutProperty::MaxWidth => {
            interpolate_len(&current.max_width, &target.max_width, 0.5).is_some()
        }
        LayoutProperty::MaxHeight => {
            interpolate_len(&current.max_height, &target.max_height, 0.5).is_some()
        }
        LayoutProperty::Padding => {
            interpolate_insets(&current.padding, &target.padding, 0.5).is_some()
        }
        LayoutProperty::Margin => {
            interpolate_insets(&current.margin, &target.margin, 0.5).is_some()
        }
        LayoutProperty::FlexBasis => {
            interpolate_flex_basis(current.flex_basis.as_ref(), target.flex_basis.as_ref(), 0.5)
                .is_some()
        }
        LayoutProperty::BorderWidth => true,
        LayoutProperty::Top => {
            interpolate_len(&current.inset.top, &target.inset.top, 0.5).is_some()
        }
        LayoutProperty::Right => {
            interpolate_len(&current.inset.right, &target.inset.right, 0.5).is_some()
        }
        LayoutProperty::Bottom => {
            interpolate_len(&current.inset.bottom, &target.inset.bottom, 0.5).is_some()
        }
        LayoutProperty::Left => {
            interpolate_len(&current.inset.left, &target.inset.left, 0.5).is_some()
        }
        LayoutProperty::RowGap | LayoutProperty::ColumnGap => true,
        LayoutProperty::FlexGrow => {
            interpolate_grow(&current.flex_grow, &target.flex_grow, 0.5).is_some()
        }
        LayoutProperty::FlexShrink => true,
    }
}

fn only_min_stated_differs(
    property: LayoutProperty,
    current: &LayoutValues,
    target: &LayoutValues,
) -> bool {
    match property {
        LayoutProperty::MinWidth => current.min_width == target.min_width,
        LayoutProperty::MinHeight => current.min_height == target.min_height,
        _ => false,
    }
}

fn interpolate_axis(from: &AxisSize, to: &AxisSize, progress: f32) -> Option<AxisSize> {
    let (Sizing::Definite(from_len), Sizing::Definite(to_len)) = (&from.sizing, &to.sizing) else {
        return None;
    };
    let len = interpolate_len(from_len, to_len, progress)?;
    let hint = match len {
        Len::Px(value) => value,
        _ => 0.0,
    };
    let mut value = to.clone();
    value.sizing = Sizing::Definite(len);
    value.hint = hint;
    Some(value)
}

fn interpolate_len(from: &Len, to: &Len, progress: f32) -> Option<Len> {
    match (from, to) {
        (Len::Px(from), Len::Px(to)) => Some(Len::Px(*from + (*to - *from) * progress)),
        (Len::Pct(from), Len::Pct(to)) => Some(Len::Pct(*from + (*to - *from) * progress)),
        _ => None,
    }
}

fn interpolate_insets(from: &LenInsets, to: &LenInsets, progress: f32) -> Option<LenInsets> {
    Some(LenInsets::new(
        interpolate_len(&from.left, &to.left, progress)?,
        interpolate_len(&from.top, &to.top, progress)?,
        interpolate_len(&from.right, &to.right, progress)?,
        interpolate_len(&from.bottom, &to.bottom, progress)?,
    ))
}

fn interpolate_insets_f32(from: Insets, to: Insets, progress: f32) -> Insets {
    Insets::new(
        crate::foundation::geom::lerp(from.left, to.left, progress),
        crate::foundation::geom::lerp(from.top, to.top, progress),
        crate::foundation::geom::lerp(from.right, to.right, progress),
        crate::foundation::geom::lerp(from.bottom, to.bottom, progress),
    )
}

fn interpolate_flex_basis(from: Option<&Len>, to: Option<&Len>, progress: f32) -> Option<Len> {
    interpolate_len(from?, to?, progress)
}

fn interpolate_grow(from: &Grow, to: &Grow, progress: f32) -> Option<Grow> {
    match (from, to) {
        (Grow::No, Grow::No) => Some(Grow::No),
        (Grow::Yes, Grow::Yes) => Some(Grow::Yes),
        (Grow::No, Grow::Yes) => Some(if progress <= 0.0 {
            Grow::No
        } else if progress >= 1.0 {
            Grow::Yes
        } else {
            Grow::Flex(crate::foundation::geom::lerp(0.0, 1.0, progress))
        }),
        (Grow::Yes, Grow::No) => Some(if progress <= 0.0 {
            Grow::Yes
        } else if progress >= 1.0 {
            Grow::No
        } else {
            Grow::Flex(crate::foundation::geom::lerp(1.0, 0.0, progress))
        }),
        (Grow::No, Grow::Flex(to)) => Some(if progress <= 0.0 {
            Grow::No
        } else {
            Grow::Flex(crate::foundation::geom::lerp(0.0, *to, progress))
        }),
        (Grow::Flex(from), Grow::No) => Some(if progress >= 1.0 {
            Grow::No
        } else {
            Grow::Flex(crate::foundation::geom::lerp(*from, 0.0, progress))
        }),
        (Grow::Yes, Grow::Flex(to)) => Some(Grow::Flex(crate::foundation::geom::lerp(
            1.0, *to, progress,
        ))),
        (Grow::Flex(from), Grow::Yes) => Some(Grow::Flex(crate::foundation::geom::lerp(
            *from, 1.0, progress,
        ))),
        (Grow::Flex(from), Grow::Flex(to)) => Some(Grow::Flex(crate::foundation::geom::lerp(
            *from, *to, progress,
        ))),
        (Grow::Split(from), Grow::Split(to)) => Some(Grow::Split(crate::foundation::geom::lerp(
            *from, *to, progress,
        ))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reactive::anim::Easing;
    use crate::{ParentElement, Styled};

    fn width_values(width: f32) -> LayoutValues {
        LayoutValues {
            width: AxisSize::sized(Len::Px(width)),
            ..LayoutValues::default()
        }
    }

    fn width_of(state: &LayoutAnimState) -> f32 {
        match state.current.width.sizing {
            Sizing::Definite(Len::Px(value)) => value,
            ref other => panic!("expected a definite width, got {other:?}"),
        }
    }

    fn linear() -> AnimSpec {
        AnimSpec::new(1.0, Easing::Linear)
    }

    #[test]
    fn a_layout_leg_travels_then_lands() {
        let mut store = AnimStore::new();
        let node = Id::from_u64(1);
        let mut state = LayoutAnimState::at(width_values(100.0));

        state.retarget(LayoutProperty::Width, &width_values(200.0), linear());
        assert!(state.advance(&mut store, node, 0.0));
        assert_eq!(width_of(&state), 100.0);
        assert!(state.advance(&mut store, node, 0.25));
        assert_eq!(width_of(&state), 125.0);
        assert!(!state.advance(&mut store, node, 1.0));
        assert_eq!(width_of(&state), 200.0);
        assert!(state.spec(LayoutProperty::Width).is_none());
        assert!(!state.active());
    }

    #[test]
    fn retargeting_mid_leg_restarts_from_the_displayed_value() {
        let mut store = AnimStore::new();
        let node = Id::from_u64(2);
        let mut state = LayoutAnimState::at(width_values(100.0));

        state.retarget(LayoutProperty::Width, &width_values(200.0), linear());
        state.advance(&mut store, node, 0.0);
        state.advance(&mut store, node, 0.25);
        assert_eq!(width_of(&state), 125.0);

        state.retarget(LayoutProperty::Width, &width_values(300.0), linear());
        assert!(state.advance(&mut store, node, 0.25));
        assert_eq!(width_of(&state), 125.0, "a retarget must not jump");
        assert!(state.advance(&mut store, node, 0.75));
        assert_eq!(
            width_of(&state),
            212.5,
            "the new leg starts at the retarget"
        );
        assert!(!state.advance(&mut store, node, 1.25));
        assert_eq!(width_of(&state), 300.0);
        assert!(!state.active());
    }

    #[test]
    fn a_non_interpolable_change_snaps() {
        let mut state = LayoutAnimState::at(width_values(100.0));
        let auto = LayoutValues {
            width: AxisSize::auto(),
            ..width_values(100.0)
        };

        state.retarget(LayoutProperty::Width, &auto, linear());
        assert_eq!(state.current.width, AxisSize::auto());
        assert!(!state.active());

        let percent = width_values(100.0);
        state.snap(LayoutProperty::Width, &percent);
        let target = LayoutValues {
            width: AxisSize::sized(Len::Pct(50.0)),
            ..width_values(100.0)
        };
        state.retarget(LayoutProperty::Width, &target, linear());
        assert_eq!(state.current.width.sizing, Sizing::Definite(Len::Pct(50.0)));
        assert!(!state.active());

        let stated_zero = LayoutValues {
            min_width: Len::Px(0.0),
            min_width_stated: true,
            ..width_values(100.0)
        };
        state.retarget(LayoutProperty::MinWidth, &stated_zero, linear());
        assert!(
            !state.active(),
            "a flag-only change has no length to travel"
        );
        assert!(state.current.min_width_stated);
    }

    fn layout_values() -> LayoutValues {
        LayoutValues {
            inset: LenInsets::ZERO,
            ..LayoutValues::default()
        }
    }

    #[test]
    fn gaps_insets_and_flex_factors_travel_on_their_own_legs() {
        let mut store = AnimStore::new();
        let node = Id::from_u64(4);
        let mut state = LayoutAnimState::at(LayoutValues {
            flex_grow: Grow::Flex(1.0),
            ..layout_values()
        });
        let target = LayoutValues {
            row_gap: 10.0,
            column_gap: 20.0,
            border: Insets::all(4.0),
            inset: LenInsets::new(Len::Px(0.0), Len::Px(40.0), Len::Px(0.0), Len::Px(0.0)),
            flex_grow: Grow::Flex(3.0),
            flex_shrink: 0.5,
            ..layout_values()
        };
        for property in [
            LayoutProperty::RowGap,
            LayoutProperty::ColumnGap,
            LayoutProperty::BorderWidth,
            LayoutProperty::Top,
            LayoutProperty::FlexGrow,
            LayoutProperty::FlexShrink,
        ] {
            state.retarget(property, &target, linear());
        }

        state.advance(&mut store, node, 0.0);
        assert!(state.advance(&mut store, node, 0.5));
        assert_eq!(state.current.row_gap, 5.0);
        assert_eq!(state.current.column_gap, 10.0);
        assert_eq!(state.current.border, Insets::all(2.0));
        assert_eq!(state.current.inset.top, Len::Px(20.0));
        assert_eq!(state.current.flex_grow, Grow::Flex(2.0));
        assert_eq!(state.current.flex_shrink, 0.75);

        assert!(!state.advance(&mut store, node, 1.0));
        assert_eq!(state.current.row_gap, 10.0);
        assert_eq!(state.current.column_gap, 20.0);
        assert_eq!(state.current.border, Insets::all(4.0));
        assert_eq!(state.current.inset.top, Len::Px(40.0));
        assert_eq!(state.current.flex_grow, Grow::Flex(3.0));
        assert_eq!(state.current.flex_shrink, 0.5);
        assert!(!state.active());
    }

    #[test]
    fn inset_and_flex_policy_changes_snap() {
        let mut state = LayoutAnimState::at(layout_values());
        let target = LayoutValues {
            inset: LenInsets::new(Len::Px(0.0), Len::Auto, Len::Px(0.0), Len::Px(0.0)),
            flex_grow: Grow::Split(1.0),
            ..layout_values()
        };

        state.retarget(LayoutProperty::Top, &target, linear());
        assert!(!state.active(), "auto has no numeric halfway point");
        assert_eq!(state.current.inset.top, Len::Auto);

        state.retarget(LayoutProperty::FlexGrow, &target, linear());
        assert!(!state.active(), "a grow-policy change is not a weight leg");
        assert_eq!(state.current.flex_grow, Grow::Split(1.0));
    }

    #[test]
    fn a_zero_grow_factor_enters_the_flex_policy() {
        let mut store = AnimStore::new();
        let node = Id::from_u64(5);
        let mut state = LayoutAnimState::at(layout_values());
        let target = LayoutValues {
            flex_grow: Grow::Flex(2.0),
            ..layout_values()
        };

        state.retarget(LayoutProperty::FlexGrow, &target, linear());
        assert!(state.active());
        state.advance(&mut store, node, 0.0);
        assert_eq!(state.current.flex_grow, Grow::No);
        assert!(state.advance(&mut store, node, 0.5));
        assert_eq!(state.current.flex_grow, Grow::Flex(1.0));
        assert!(!state.advance(&mut store, node, 1.0));
        assert_eq!(state.current.flex_grow, Grow::Flex(2.0));
    }

    #[test]
    fn the_extended_values_reach_the_layout_input() {
        use crate::tree::element::div;

        let element = div().size(SizeClass::fixed(120.0, 40.0)).into_data();
        let values = LayoutValues {
            border: Insets::all(3.0),
            inset: LenInsets::new(Len::Px(1.0), Len::Px(2.0), Len::Px(3.0), Len::Px(4.0)),
            row_gap: 10.0,
            column_gap: 20.0,
            flex_grow: Grow::Flex(2.0),
            flex_shrink: 0.4,
            ..element.animated_layout()
        };
        let mut input = LayoutInput::from_layout(&element.layout);
        values.apply_to_input(&mut input);

        assert_eq!(input.placement.inset.left, Len::Px(1.0));
        assert_eq!(input.box_model.border, Insets::all(3.0));
        assert_eq!(input.placement.inset.top, Len::Px(2.0));
        assert_eq!(input.placement.inset.right, Len::Px(3.0));
        assert_eq!(input.placement.inset.bottom, Len::Px(4.0));
        assert_eq!(input.row_gap, 10.0);
        assert_eq!(input.column_gap, 20.0);
        assert_eq!(input.style_grow_x, Grow::Flex(2.0));
        assert_eq!(input.style_grow_y, Grow::Flex(2.0));
        assert_eq!(input.flex_shrink, Some(0.4));
    }

    #[test]
    fn a_travelling_width_reflows_its_siblings() {
        use crate::cx::Cx;
        use crate::foundation::geom::Size;
        use crate::layout::engine::{BuiltinLayout, MonospaceMeasure};
        use crate::layout::{Constraints, LayoutEngine};
        use crate::tree::element::div;
        use crate::tree::reconcile::Reconciler;

        fn child_class(width: f32) -> SizeClass {
            SizeClass {
                width: AxisSize::sized(Len::Px(width)),
                height: AxisSize::fixed(20.0),
                grow_x: Grow::No,
                grow_y: Grow::No,
            }
        }

        let mut animations = AnimStore::new();
        let mut cx = Cx::new(&mut animations, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render(
            div()
                .row()
                .cross_align(0.0)
                .child(div().size(child_class(100.0)))
                .child(div().size(child_class(100.0))),
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        let (first, second) = {
            let children = &reconciler.node(root).expect("root").children;
            (children[0], children[1])
        };
        let constraints = Constraints::loose(Size::new(400.0, 300.0));
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(&mut reconciler, root, constraints);
        assert_eq!(
            reconciler
                .node(second)
                .expect("second")
                .element
                .state
                .layout
                .border_box
                .origin
                .x,
            100.0
        );

        {
            let node = reconciler.node_mut(first).expect("first");
            node.element.state.layout_anim.retarget(
                LayoutProperty::Width,
                &width_values(200.0),
                linear(),
            );
            node.element.state.layout.dirty = true;
        }
        {
            let node = reconciler.node_mut(first).expect("first");
            node.element
                .state
                .layout_anim
                .advance(&mut animations, Id::from_u64(3), 0.5);
            node.element
                .state
                .layout_anim
                .advance(&mut animations, Id::from_u64(3), 1.0);
        }
        engine.solve(&mut reconciler, root, constraints);

        assert_eq!(
            reconciler
                .node(first)
                .expect("first")
                .element
                .state
                .layout
                .border_box
                .size
                .w,
            150.0
        );
        assert_eq!(
            reconciler
                .node(second)
                .expect("second")
                .element
                .state
                .layout
                .border_box
                .origin
                .x,
            150.0,
            "the sibling follows the interpolated width, not the declared one"
        );
    }
}
