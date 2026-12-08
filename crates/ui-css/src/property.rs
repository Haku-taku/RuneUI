//! The property table: one row per authored property.
//!
//! Every row generates the `Declaration` variant, its `PropertySpec` constant, the
//! `PropertyId` discriminant, and the arm that resolves it into a `ComputedStyle`.
//! Adding a property is one row.

use ui_core::layout::{JustifyContent, Len, LenInsets, Position};
use ui_core::render::draw::{Gradient, GradientAxis};
use ui_core::style::{RelativeLengths, RelativeSource};
use ui_core::text::{
    DecorationLines, Features, FontKerning, FontStyle, FontVariantCaps, FontVariantEastAsian,
    FontVariantLigatures, FontVariantNumeric, FontVariantPosition, GenericFamily, LineHeight,
    LineLimit, TextAlign, TextDecorationStyle, TextProperty, Variations, Weight, WhiteSpace,
};
use ui_core::{Color, Corners, CursorShape, LayoutProperty, PaintProperty};

use crate::computed::ComputedStyle;
use crate::transition::{TransitionEasings, TransitionList, TransitionProperties, TransitionTimes};
use crate::value::specified;
use crate::value::{ColorValue, GrowValue, SizeValue, Value};
use crate::variable::{VariableSet, resolve, takes_parent};

macro_rules! authored_type {
    ($computed:ty, $specified:ty) => {
        $specified
    };
    ($computed:ty) => {
        $computed
    };
}

fn resolve_computed_source<S: specified::Compute<T>, T: Clone>(
    value: &Value<S>,
    initial: T,
    inherited: bool,
    parent: Option<&T>,
    variables: &VariableSet,
    font: f32,
    root: f32,
) -> (T, Option<RelativeSource>) {
    match value {
        Value::Literal(value) => (value.compute_value(font, root), value.relative_source()),
        Value::Var(property, fallback) => {
            if let Some(value) = variables.token(*property).and_then(S::from_token) {
                return (value.compute_value(font, root), value.relative_source());
            }
            match fallback {
                Some(value) => resolve_computed_source(
                    value, initial, inherited, parent, variables, font, root,
                ),
                None => (initial, None),
            }
        }
        Value::Inherit => (parent.cloned().unwrap_or(initial), None),
        Value::Unset if inherited => (parent.cloned().unwrap_or(initial), None),
        Value::Initial | Value::Unset => (initial, None),
    }
}

/// Which engine work a changed value schedules.
///
/// Metadata, never an authoring surface: an author writes `background-color`, not
/// "paint". A property that cannot name its invalidation class is not in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Invalidates {
    Paint,
    Layout,
    Hit,
    Text,
}

/// One property's metadata and the value it takes when nothing declares it.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertySpec<T> {
    pub name: &'static str,
    pub inherited: bool,
    pub animatable: bool,
    pub invalidates: Invalidates,
    pub initial: T,
}

/// `pointer-events`: only whether the node is a hit target, never what it can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerEvents {
    #[default]
    Auto,
    None,
}

/// `border-style`: v1 draws only a solid rule; `none` reserves nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BorderStyle {
    #[default]
    None,
    Solid,
    Dashed,
    Dotted,
}

/// CSS `visibility`: the element keeps its box but stops painting its own content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Visibility {
    #[default]
    Visible,
    Hidden,
}

/// `aspect-ratio`: a preferred width/height ratio; `None` is `auto`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AspectRatio(pub Option<f32>);

impl AspectRatio {
    pub const AUTO: Self = Self(None);

    pub const fn new(ratio: f32) -> Self {
        Self(Some(ratio))
    }

    pub const fn ratio(self) -> Option<f32> {
        self.0
    }
}

/// One CSS `box-shadow` layer.
/// An omitted colour uses `color`; offsets and spread may be negative, blur may not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub colour: Option<Color>,
    pub inset: bool,
}

impl ShadowLayer {
    /// A layer offset by `(dx, dy)` with no spread, in the current colour.
    pub const fn new(dx: f32, dy: f32, blur: f32) -> Self {
        Self {
            dx,
            dy,
            blur,
            spread: 0.0,
            colour: None,
            inset: false,
        }
    }

    pub const fn spread(mut self, spread: f32) -> Self {
        self.spread = spread;
        self
    }

    pub const fn colour(mut self, colour: Color) -> Self {
        self.colour = Some(colour);
        self
    }

    pub const fn inset(mut self) -> Self {
        self.inset = true;
        self
    }
}

/// A `background-image` value.
///
/// The subset carries one two-stop linear gradient: CSS's first and last stop at
/// 0% and 100%, which is exactly the engine's [`Gradient`] with its default stops.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum BackgroundImage {
    #[default]
    None,
    Linear(Gradient),
}

impl BackgroundImage {
    /// A full-box gradient from `from` to `to` along `axis`.
    pub const fn linear(from: Color, to: Color, axis: GradientAxis) -> Self {
        Self::Linear(Gradient::new(from, to, axis))
    }

    /// The engine value, or `None` for `background-image: none`.
    pub fn gradient(self) -> Option<Gradient> {
        match self {
            Self::None => None,
            Self::Linear(gradient) => Some(gradient),
        }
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

    pub fn layers_mut(&mut self) -> &mut [ShadowLayer] {
        match self {
            Self::None => &mut [],
            Self::Shadow(layer) => std::slice::from_mut(layer),
            Self::Layers(layers) => layers,
        }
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

/// The two-axis value `gap` accepts; one value states both axes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GapValue {
    pub row: f32,
    pub column: f32,
}

impl GapValue {
    pub const ZERO: Self = Self {
        row: 0.0,
        column: 0.0,
    };

    pub const fn all(value: f32) -> Self {
        Self {
            row: value,
            column: value,
        }
    }
}

impl From<f32> for GapValue {
    fn from(value: f32) -> Self {
        Self::all(value)
    }
}

impl From<f32> for Value<GapValue> {
    fn from(value: f32) -> Self {
        Self::Literal(GapValue::all(value))
    }
}

/// The `font-variant` shorthand: the five longhands expanded together.
///
/// `normal` resets every field. `none` turns ligatures off and resets the rest,
/// which is how the CSS shorthand is defined.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontVariantValue {
    pub ligatures: FontVariantLigatures,
    pub caps: FontVariantCaps,
    pub numeric: FontVariantNumeric,
    pub east_asian: FontVariantEastAsian,
    pub position: FontVariantPosition,
}

impl FontVariantValue {
    pub const NORMAL: Self = Self {
        ligatures: FontVariantLigatures::NORMAL,
        caps: FontVariantCaps::Normal,
        numeric: FontVariantNumeric::NORMAL,
        east_asian: FontVariantEastAsian::NORMAL,
        position: FontVariantPosition::Normal,
    };

    pub const NONE: Self = Self {
        ligatures: FontVariantLigatures::NONE,
        caps: FontVariantCaps::Normal,
        numeric: FontVariantNumeric::NORMAL,
        east_asian: FontVariantEastAsian::NORMAL,
        position: FontVariantPosition::Normal,
    };
}

/// What a container does with content outside its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverflowValue {
    #[default]
    Visible,
    Hidden,
    Clip,
    Scroll,
    Auto,
}

impl OverflowValue {
    /// `auto` and `scroll` both scroll; `clip` and `hidden` both cut.
    pub fn overflow(self) -> ui_core::layout::Overflow {
        match self {
            Self::Visible => ui_core::layout::Overflow::Visible,
            Self::Clip => ui_core::layout::Overflow::Clip,
            Self::Hidden => ui_core::layout::Overflow::Hidden,
            Self::Scroll | Self::Auto => ui_core::layout::Overflow::Scroll,
        }
    }

    /// The computed values of the two axes, after CSS Overflow 3 §3.1's
    /// adjustment: `visible` next to a scrolling axis becomes `auto`, and next
    /// to a clipping axis becomes `hidden`.
    pub fn pair(x: Self, y: Self) -> (Self, Self) {
        let (mut x, mut y) = (x, y);
        if x == Self::Visible {
            x = match y {
                Self::Scroll | Self::Auto => Self::Auto,
                Self::Hidden | Self::Clip => Self::Hidden,
                Self::Visible => Self::Visible,
            };
        }
        if y == Self::Visible {
            y = match x {
                Self::Scroll | Self::Auto => Self::Auto,
                Self::Hidden | Self::Clip => Self::Hidden,
                Self::Visible => Self::Visible,
            };
        }
        (x, y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollBehaviorValue {
    #[default]
    Auto,
    Smooth,
}

impl ScrollBehaviorValue {
    pub fn behavior(self) -> ui_core::input::scroll::ScrollBehavior {
        match self {
            Self::Auto => ui_core::input::scroll::ScrollBehavior::Auto,
            Self::Smooth => ui_core::input::scroll::ScrollBehavior::Smooth,
        }
    }
}

/// How a row or column aligns its children on the cross axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlignItems {
    #[default]
    Stretch,
    Start,
    Center,
    End,
    Baseline,
}

impl AlignItems {
    /// The engine's `(stretch, position, baseline)` triple for this CSS value.
    pub fn cross_axis(self) -> (f32, f32, bool) {
        match self {
            Self::Stretch => (1.0, 0.0, false),
            Self::Start => (0.0, 0.0, false),
            Self::Center => (0.0, 0.5, false),
            Self::End => (0.0, 1.0, false),
            Self::Baseline => (0.0, 0.0, true),
        }
    }
}

/// A child's own alignment within its parent's cross axis or grid cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlignSelf {
    #[default]
    Auto,
    Stretch,
    Start,
    Center,
    End,
    Baseline,
}

impl AlignSelf {
    /// Grid items use `Align` directly; `auto` and `baseline` defer to the parent.
    pub fn grid_align(self) -> Option<ui_core::layout::Align> {
        match self {
            Self::Stretch => Some(ui_core::layout::Align::Stretch),
            Self::Start => Some(ui_core::layout::Align::Start),
            Self::Center => Some(ui_core::layout::Align::Center),
            Self::End => Some(ui_core::layout::Align::End),
            Self::Auto | Self::Baseline => None,
        }
    }

    /// A flow item's cross-axis override; `auto` keeps the line's rule.
    pub fn cross_axis(self) -> Option<(f32, f32, bool)> {
        match self {
            Self::Stretch => Some((1.0, 0.0, false)),
            Self::Start => Some((0.0, 0.0, false)),
            Self::Center => Some((0.0, 0.5, false)),
            Self::End => Some((0.0, 1.0, false)),
            Self::Baseline => Some((0.0, 0.0, true)),
            Self::Auto => None,
        }
    }
}

macro_rules! properties {
    ($(
        $variant:ident {
            field: $field:ident,
            spec: $spec:ident,
            name: $name:literal,
            ty: $ty:ty,
            $(specified: $specified:ty,)?
            initial: $initial:expr,
            inherited: $inherited:literal,
            animatable: $animatable:literal,
            paint: $paint:expr,
            invalidates: $invalidates:ident,
        }
    )*) => {
        /// One authored property value.
        #[derive(Clone, Debug, PartialEq)]
        pub enum Declaration {
            Custom(crate::custom::CustomPropertyDeclaration),
            Pending(crate::pending::PendingDeclaration),
            $( $variant(Value<authored_type!($ty $(, $specified)?)>), )*
            /// The `inset` shorthand; resolution writes the four edge longhands.
            Inset(Value<specified::Insets>),
            /// The `overflow` shorthand; resolution writes both axes.
            Overflow(Value<OverflowValue>),
            /// The `gap` shorthand; resolution writes the row and column longhands.
            Gap(Value<specified::Gap>),
            /// The `text-decoration` shorthand; resolution writes the line longhand.
            TextDecoration(Value<DecorationLines>),
            /// The `font-variant` shorthand; resolution writes the five longhands.
            FontVariant(Value<FontVariantValue>),
            /// The transition shorthand: a list, so it is not a scalar table row.
            Transition(TransitionList),
        }

        impl Declaration {
            pub(crate) fn applies_to_placeholder(&self) -> bool {
                use PropertyId::*;
                matches!(self, Self::Custom(_) | Self::TextDecoration(_) | Self::FontVariant(_))
                    || self.property_id().is_some_and(|property| matches!(property,
                        Color | Opacity | FontSize | FontWeight | FontStyle | FontFamily
                        | FontVariationSettings | FontFeatureSettings | FontKerning
                        | FontVariantLigatures | FontVariantCaps | FontVariantNumeric
                        | FontVariantEastAsian | FontVariantPosition | LetterSpacing
                        | WordSpacing | WhiteSpace | OverflowWrap | TextDecorationLine
                        | TextDecorationStyle))
            }

            /// The scalar property this declaration sets; `None` for `transition`.
            pub fn property_id(&self) -> Option<PropertyId> {
                match self {
                    Self::Custom(_) => None,
                    Self::Pending(value) => match value.id() {
                        crate::pending::DeclarationId::Property(property) => Some(property),
                        crate::pending::DeclarationId::Shorthand(_) => None,
                    },
                    $( Self::$variant(_) => Some(PropertyId::$variant), )*
                    Self::Inset(_) => None,
                    Self::Overflow(_) => None,
                    Self::Gap(_) => None,
                    Self::TextDecoration(_) => None,
                    Self::FontVariant(_) => None,
                    Self::Transition(_) => None,
                }
            }

            pub(crate) fn resolve_into(
                &self,
                style: &mut ComputedStyle,
                variables: &VariableSet,
                parent: Option<&ComputedStyle>,
            ) {
                match self {
                    Self::Custom(_) => {},
                    Self::Pending(value) => {
                        for declaration in value.resolve(&style.custom_properties, variables) {
                            declaration.resolve_into(style, variables, parent);
                        }
                    }
                    $(
                        Self::$variant(value) => {
                            let (computed, relative) = resolve_computed_source(
                                value,
                                $spec.initial,
                                $spec.inherited,
                                parent.and_then(|parent| parent.$field.as_ref()),
                                variables,
                                if PropertyId::$variant == PropertyId::FontSize {
                                    parent.and_then(|parent| parent.font_size).unwrap_or(FONT_SIZE.initial)
                                } else {
                                    style.font_size.or_else(|| parent.and_then(|parent| parent.font_size)).unwrap_or(FONT_SIZE.initial)
                                },
                                style.context.root_font_size,
                            );
                            style.$field = Some(computed);
                            PropertyId::$variant.replace_relative(&mut style.relative, relative);
                            if let Some(text) = PropertyId::$variant.text() {
                                style.dependencies.set_parent(
                                    text,
                                    takes_parent(value, $spec.inherited, variables),
                                );
                            }
                            if let Some(paint) = PropertyId::$variant.paint() {
                                style.dependencies.set_parent(
                                    paint,
                                    takes_parent(value, $spec.inherited, variables),
                                );
                            }
                            if let Some(layout) = PropertyId::$variant.layout() {
                                style.dependencies.set_parent(
                                    layout,
                                    takes_parent(value, $spec.inherited, variables),
                                );
                            }
                        }
                    )*
                    Self::Inset(value) => {
                        for property in [
                            LayoutProperty::Left,
                            LayoutProperty::Top,
                            LayoutProperty::Right,
                            LayoutProperty::Bottom,
                        ] {
                            style.dependencies.set_parent(property, takes_parent(value, false, variables));
                        }
                        let font = style.font_size.or_else(|| parent.and_then(|parent| parent.font_size)).unwrap_or(FONT_SIZE.initial);
                        let parent = parent.and_then(ComputedStyle::inset);
                        let (inset, relative) = resolve_computed_source(
                            value,
                            LenInsets::AUTO,
                            false,
                            parent.as_ref(),
                            variables,
                            font,
                            style.context.root_font_size,
                        );
                        style.inset_left = Some(inset.left);
                        style.inset_top = Some(inset.top);
                        style.inset_right = Some(inset.right);
                        style.inset_bottom = Some(inset.bottom);
                        style.relative.replace_inset_edges(match relative {
                            Some(RelativeSource::Edges(edges)) => Some(edges),
                            _ => None,
                        });
                    }
                    Self::Overflow(value) => {
                        let parent_x = parent.and_then(|parent| parent.overflow_x);
                        let parent_y = parent.and_then(|parent| parent.overflow_y);
                        style.overflow_x = Some(resolve(
                            value,
                            OverflowValue::Visible,
                            false,
                            parent_x.as_ref(),
                            variables,
                        ));
                        style.overflow_y = Some(resolve(
                            value,
                            OverflowValue::Visible,
                            false,
                            parent_y.as_ref(),
                            variables,
                        ));
                    }
                    Self::Gap(value) => {
                        for property in [LayoutProperty::RowGap, LayoutProperty::ColumnGap] {
                            style.dependencies.set_parent(property, takes_parent(value, false, variables));
                        }
                        let parent_gap = parent.map(|parent| GapValue {
                            row: parent.row_gap.unwrap_or(0.0),
                            column: parent.column_gap.unwrap_or(0.0),
                        });
                        let (gap, relative) = resolve_computed_source(
                            value,
                            GapValue::ZERO,
                            false,
                            parent_gap.as_ref(),
                            variables,
                            style
                                .font_size
                                .or_else(|| parent.and_then(|parent| parent.font_size))
                                .unwrap_or(FONT_SIZE.initial),
                            style.context.root_font_size,
                        );
                        style.row_gap = Some(gap.row);
                        style.column_gap = Some(gap.column);
                        match relative {
                            Some(RelativeSource::Gap(gap)) => {
                                style
                                    .relative
                                    .replace_layout(LayoutProperty::RowGap, gap.row);
                                style
                                    .relative
                                    .replace_layout(LayoutProperty::ColumnGap, gap.column);
                            }
                            _ => {
                                style
                                    .relative
                                    .replace_layout(LayoutProperty::RowGap, None);
                                style
                                    .relative
                                    .replace_layout(LayoutProperty::ColumnGap, None);
                            }
                        }
                    }
                    Self::TextDecoration(value) => {
                        style.text_decoration_line = Some(resolve(
                            value,
                            DecorationLines::NONE,
                            false,
                            parent.and_then(|parent| parent.text_decoration_line.as_ref()),
                            variables,
                        ));
                        style.text_decoration_style = Some(if takes_parent(value, false, variables) {
                            parent.and_then(|parent| parent.text_decoration_style).unwrap_or_default()
                        } else {
                            TextDecorationStyle::Solid
                        });
                    }
                    Self::FontVariant(value) => {
                        let parent = parent.map(|parent| FontVariantValue {
                            ligatures: parent.font_variant_ligatures.unwrap_or_default(),
                            caps: parent.font_variant_caps.unwrap_or_default(),
                            numeric: parent.font_variant_numeric.unwrap_or_default(),
                            east_asian: parent.font_variant_east_asian.unwrap_or_default(),
                            position: parent.font_variant_position.unwrap_or_default(),
                        });
                        let variant = resolve(
                            value,
                            FontVariantValue::NORMAL,
                            true,
                            parent.as_ref(),
                            variables,
                        );
                        style.font_variant_ligatures = Some(variant.ligatures);
                        style.font_variant_caps = Some(variant.caps);
                        style.font_variant_numeric = Some(variant.numeric);
                        style.font_variant_east_asian = Some(variant.east_asian);
                        style.font_variant_position = Some(variant.position);
                    }
                    Self::Transition(list) => {
                        let components = list.components();
                        style.transition_property = Some(components.properties);
                        style.transition_duration = Some(components.durations);
                        style.transition_timing_function = Some(components.easings);
                        style.transition_delay = Some(components.delays);
                    }
                }
            }
        }

        $(
            /// One property's metadata and initial value.
            pub const $spec: PropertySpec<$ty> = PropertySpec {
                name: $name,
                inherited: $inherited,
                animatable: $animatable,
                invalidates: Invalidates::$invalidates,
                initial: $initial,
            };
        )*

        /// The identity of one authored property, stable across runs.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum PropertyId {
            $( $variant, )*
        }

        impl PropertyId {
            pub(crate) fn unset(self) -> Declaration {
                match self { $( Self::$variant => Declaration::$variant(Value::Unset), )* }
            }

            pub(crate) fn inherit(self) -> Declaration {
                match self { $( Self::$variant => Declaration::$variant(Value::Inherit), )* }
            }

            pub(crate) fn initial(self) -> Declaration {
                match self { $( Self::$variant => Declaration::$variant(Value::Initial), )* }
            }
            /// Every property in table order.
            pub const ALL: &'static [PropertyId] = &[ $( PropertyId::$variant, )* ];

            pub const fn name(self) -> &'static str {
                match self { $( Self::$variant => $name, )* }
            }

            pub const fn inherited(self) -> bool {
                match self { $( Self::$variant => $inherited, )* }
            }

            /// The engine paint property this one travels on, when it can travel.
            pub const fn paint(self) -> Option<PaintProperty> {
                match self { $( Self::$variant => $paint, )* }
            }

            /// The engine text-metric clock this one travels on, when it can travel.
            ///
            /// A metric travels by re-measuring the block, so it is not a paint property:
            /// the two channels are distinct even when one CSS shorthand covers both.
            pub const fn text(self) -> Option<TextProperty> {
                match self {
                    Self::FontSize => Some(TextProperty::Size),
                    Self::FontWeight => Some(TextProperty::Weight),
                    Self::LetterSpacing => Some(TextProperty::LetterSpacing),
                    Self::WordSpacing => Some(TextProperty::WordSpacing),
                    Self::LineHeight => Some(TextProperty::LineHeight),
                    Self::TextIndent => Some(TextProperty::Indent),
                    _ => None,
                }
            }

            /// The engine layout property this one travels on, when it can travel.
            pub const fn layout(self) -> Option<LayoutProperty> {
                match self {
                    Self::Width => Some(LayoutProperty::Width),
                    Self::Height => Some(LayoutProperty::Height),
                    Self::MinWidth => Some(LayoutProperty::MinWidth),
                    Self::MinHeight => Some(LayoutProperty::MinHeight),
                    Self::MaxWidth => Some(LayoutProperty::MaxWidth),
                    Self::MaxHeight => Some(LayoutProperty::MaxHeight),
                    Self::Padding => Some(LayoutProperty::Padding),
                    Self::Margin => Some(LayoutProperty::Margin),
                    Self::FlexBasis => Some(LayoutProperty::FlexBasis),
                    Self::BorderWidth => Some(LayoutProperty::BorderWidth),
                    Self::Top => Some(LayoutProperty::Top),
                    Self::Right => Some(LayoutProperty::Right),
                    Self::Bottom => Some(LayoutProperty::Bottom),
                    Self::Left => Some(LayoutProperty::Left),
                    Self::RowGap => Some(LayoutProperty::RowGap),
                    Self::ColumnGap => Some(LayoutProperty::ColumnGap),
                    Self::FlexGrow => Some(LayoutProperty::FlexGrow),
                    Self::FlexShrink => Some(LayoutProperty::FlexShrink),
                    _ => None,
                }
            }

            pub const fn animatable(self) -> bool {
                self.paint().is_some() || self.text().is_some() || self.layout().is_some()
            }

            fn replace_relative(
                self,
                relative: &mut RelativeLengths,
                source: Option<RelativeSource>,
            ) {
                match self {
                    Self::Padding => {
                        relative.replace_padding_edges(match source {
                            Some(RelativeSource::Edges(edges)) => Some(edges),
                            _ => None,
                        });
                        return;
                    }
                    Self::Margin => {
                        relative.replace_margin_edges(match source {
                            Some(RelativeSource::Edges(edges)) => Some(edges),
                            _ => None,
                        });
                        return;
                    }
                    Self::Transform => {
                        relative.set_transform(match source {
                            Some(RelativeSource::Transform(transform)) => Some(transform),
                            _ => None,
                        });
                        return;
                    }
                    Self::TransformOrigin => {
                        relative.set_transform_origin(match source {
                            Some(RelativeSource::TransformOrigin(origin)) => Some(origin),
                            _ => None,
                        });
                        return;
                    }
                    Self::BorderRadius => {
                        relative.set_radius(match source {
                            Some(RelativeSource::Corners(corners)) => Some(corners),
                            _ => None,
                        });
                        return;
                    }
                    Self::BoxShadow => {
                        relative.set_shadows(match source {
                            Some(RelativeSource::Shadows(shadows)) => Some(shadows),
                            _ => None,
                        });
                        return;
                    }
                    _ => {}
                }
                let math = match source {
                    Some(RelativeSource::One(math)) => Some(math),
                    _ => None,
                };
                if let Some(text) = self.text() {
                    relative.replace_text(text, math);
                } else if let Some(layout) = self.layout() {
                    relative.replace_layout(layout, math);
                } else if let Some(paint) = self.paint() {
                    relative.replace_paint(paint, math);
                }
            }

            pub const fn invalidates(self) -> Invalidates {
                match self { $( Self::$variant => Invalidates::$invalidates, )* }
            }
        }

        impl ComputedStyle {
            /// An inherited property with no declaration takes the parent's value.
            pub(crate) fn inherit_missing_from(&mut self, parent: Option<&ComputedStyle>) {
                let Some(parent) = parent else {
                    return;
                };
                if self.color.is_none() && parent.color.is_some() {
                    self.dependencies.set_parent(PaintProperty::Color, true);
                }
                $(
                    if $inherited && self.$field.is_none() {
                        self.$field = parent.$field.clone();
                        if parent.$field.is_some()
                            && let Some(text) = PropertyId::$variant.text()
                        {
                            self.dependencies.set_parent(text, true);
                        }
                    }
                )*
            }
        }
    };
}

properties! {
    BackgroundColor {
        field: background_color,
        spec: BACKGROUND_COLOR,
        name: "background-color",
        ty: Color,
        initial: Color::TRANSPARENT,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Fill),
        invalidates: Paint,
    }
    BackgroundImage {
        field: background_image,
        spec: BACKGROUND_IMAGE,
        name: "background-image",
        ty: BackgroundImage,
        initial: BackgroundImage::None,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
    Color {
        field: color,
        spec: COLOR,
        name: "color",
        ty: Color,
        initial: Color::TRANSPARENT,
        inherited: true,
        animatable: true,
        paint: Some(PaintProperty::Color),
        invalidates: Paint,
    }
    FontSize {
        field: font_size,
        spec: FONT_SIZE,
        name: "font-size",
        ty: f32,
        specified: specified::LengthPercentage,
        initial: 14.0,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontWeight {
        field: font_weight,
        spec: FONT_WEIGHT,
        name: "font-weight",
        ty: Weight,
        initial: Weight::REGULAR,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontStyle {
        field: font_style,
        spec: FONT_STYLE,
        name: "font-style",
        ty: FontStyle,
        initial: FontStyle::Normal,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontFamily {
        field: font_family,
        spec: FONT_FAMILY,
        name: "font-family",
        ty: ui_core::text::Family,
        specified: GenericFamily,
        initial: ui_core::text::Family::Generic(GenericFamily::SystemUi),
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontVariationSettings {
        field: font_variation_settings,
        spec: FONT_VARIATION_SETTINGS,
        name: "font-variation-settings",
        ty: Variations,
        initial: Variations::NONE,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontFeatureSettings {
        field: font_feature_settings,
        spec: FONT_FEATURE_SETTINGS,
        name: "font-feature-settings",
        ty: Features,
        initial: Features::NONE,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontKerning {
        field: font_kerning,
        spec: FONT_KERNING,
        name: "font-kerning",
        ty: FontKerning,
        initial: FontKerning::Auto,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontVariantLigatures {
        field: font_variant_ligatures,
        spec: FONT_VARIANT_LIGATURES,
        name: "font-variant-ligatures",
        ty: FontVariantLigatures,
        initial: FontVariantLigatures::NORMAL,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontVariantCaps {
        field: font_variant_caps,
        spec: FONT_VARIANT_CAPS,
        name: "font-variant-caps",
        ty: FontVariantCaps,
        initial: FontVariantCaps::Normal,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontVariantNumeric {
        field: font_variant_numeric,
        spec: FONT_VARIANT_NUMERIC,
        name: "font-variant-numeric",
        ty: FontVariantNumeric,
        initial: FontVariantNumeric::NORMAL,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontVariantEastAsian {
        field: font_variant_east_asian,
        spec: FONT_VARIANT_EAST_ASIAN,
        name: "font-variant-east-asian",
        ty: FontVariantEastAsian,
        initial: FontVariantEastAsian::NORMAL,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    FontVariantPosition {
        field: font_variant_position,
        spec: FONT_VARIANT_POSITION,
        name: "font-variant-position",
        ty: FontVariantPosition,
        initial: FontVariantPosition::Normal,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    LetterSpacing {
        field: letter_spacing,
        spec: LETTER_SPACING,
        name: "letter-spacing",
        ty: f32,
        specified: specified::Length,
        initial: 0.0,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    WordSpacing {
        field: word_spacing,
        spec: WORD_SPACING,
        name: "word-spacing",
        ty: f32,
        specified: specified::Length,
        initial: 0.0,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    LineHeight {
        field: line_height,
        spec: LINE_HEIGHT,
        name: "line-height",
        ty: LineHeight,
        specified: specified::LineHeight,
        initial: LineHeight::Normal,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    TextAlign {
        field: text_align,
        spec: TEXT_ALIGN,
        name: "text-align",
        ty: TextAlign,
        initial: TextAlign::Start,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    TextIndent {
        field: text_indent,
        spec: TEXT_INDENT,
        name: "text-indent",
        ty: f32,
        specified: specified::Length,
        initial: 0.0,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    LineClamp {
        field: line_clamp,
        spec: LINE_CLAMP,
        name: "line-clamp",
        ty: LineLimit,
        initial: LineLimit::None,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    WhiteSpace {
        field: white_space,
        spec: WHITE_SPACE,
        name: "white-space",
        ty: WhiteSpace,
        initial: WhiteSpace::Normal,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    OverflowWrap {
        field: overflow_wrap,
        spec: OVERFLOW_WRAP,
        name: "overflow-wrap",
        ty: ui_core::text::OverflowWrap,
        initial: ui_core::text::OverflowWrap::Normal,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    TextDecorationLine {
        field: text_decoration_line,
        spec: TEXT_DECORATION_LINE,
        name: "text-decoration-line",
        ty: DecorationLines,
        initial: DecorationLines::NONE,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    TextDecorationStyle {
        field: text_decoration_style,
        spec: TEXT_DECORATION_STYLE,
        name: "text-decoration-style",
        ty: TextDecorationStyle,
        initial: TextDecorationStyle::Solid,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Text,
    }
    BorderRadius {
        field: border_radius,
        spec: BORDER_RADIUS,
        name: "border-radius",
        ty: Corners,
        specified: specified::Corners,
        initial: Corners::ZERO,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Radius),
        invalidates: Paint,
    }
    BorderWidth {
        field: border_width,
        spec: BORDER_WIDTH,
        name: "border-width",
        ty: f32,
        specified: specified::Length,
        initial: 3.0,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::BorderWidth),
        invalidates: Layout,
    }
    BorderStyle {
        field: border_style,
        spec: BORDER_STYLE,
        name: "border-style",
        ty: BorderStyle,
        initial: BorderStyle::None,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
    BorderColor {
        field: border_color,
        spec: BORDER_COLOR,
        name: "border-color",
        ty: ColorValue,
        initial: ColorValue::CurrentColor,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::BorderColor),
        invalidates: Paint,
    }
    OutlineWidth {
        field: outline_width,
        spec: OUTLINE_WIDTH,
        name: "outline-width",
        ty: f32,
        specified: specified::Length,
        initial: 3.0,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::OutlineWidth),
        invalidates: Paint,
    }
    OutlineStyle {
        field: outline_style,
        spec: OUTLINE_STYLE,
        name: "outline-style",
        ty: BorderStyle,
        initial: BorderStyle::None,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
    OutlineColor {
        field: outline_color,
        spec: OUTLINE_COLOR,
        name: "outline-color",
        ty: ColorValue,
        initial: ColorValue::CurrentColor,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::OutlineColor),
        invalidates: Paint,
    }
    OutlineOffset {
        field: outline_offset,
        spec: OUTLINE_OFFSET,
        name: "outline-offset",
        ty: f32,
        specified: specified::Length,
        initial: 0.0,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::OutlineOffset),
        invalidates: Paint,
    }
    BoxShadow {
        field: box_shadow,
        spec: BOX_SHADOW,
        name: "box-shadow",
        ty: BoxShadow,
        specified: specified::BoxShadow,
        initial: BoxShadow::None,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Shadow),
        invalidates: Paint,
    }
    Opacity {
        field: opacity,
        spec: OPACITY,
        name: "opacity",
        ty: f32,
        initial: 1.0,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Opacity),
        invalidates: Paint,
    }
    Visibility {
        field: visibility,
        spec: VISIBILITY,
        name: "visibility",
        ty: Visibility,
        initial: Visibility::Visible,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
    BoxSizing {
        field: box_sizing,
        spec: BOX_SIZING,
        name: "box-sizing",
        ty: ui_core::layout::BoxSizing,
        initial: ui_core::layout::BoxSizing::ContentBox,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    Transform {
        field: transform,
        spec: TRANSFORM,
        name: "transform",
        ty: ui_core::render::transform::TransformList,
        specified: specified::TransformList,
        initial: ui_core::render::transform::TransformList::NONE,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::Transform),
        invalidates: Paint,
    }
    TransformOrigin {
        field: transform_origin,
        spec: TRANSFORM_ORIGIN,
        name: "transform-origin",
        ty: ui_core::render::transform::TransformOrigin,
        specified: specified::TransformOrigin,
        initial: ui_core::render::transform::TransformOrigin::CENTER,
        inherited: false,
        animatable: true,
        paint: Some(PaintProperty::TransformOrigin),
        invalidates: Paint,
    }
    Padding {
        field: padding,
        spec: PADDING,
        name: "padding",
        ty: ui_core::layout::LenInsets,
        specified: specified::Insets,
        initial: ui_core::layout::LenInsets::ZERO,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    Margin {
        field: margin,
        spec: MARGIN,
        name: "margin",
        ty: ui_core::layout::LenInsets,
        specified: specified::Insets,
        initial: ui_core::layout::LenInsets::ZERO,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    Position {
        field: position,
        spec: POSITION,
        name: "position",
        ty: Position,
        initial: Position::Static,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    ZIndex {
        field: z_index,
        spec: Z_INDEX,
        name: "z-index",
        ty: i32,
        initial: 0,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    OverflowX {
        field: overflow_x,
        spec: OVERFLOW_X,
        name: "overflow-x",
        ty: OverflowValue,
        initial: OverflowValue::Visible,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    OverflowY {
        field: overflow_y,
        spec: OVERFLOW_Y,
        name: "overflow-y",
        ty: OverflowValue,
        initial: OverflowValue::Visible,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    OverscrollBehaviorX {
        field: overscroll_behavior_x,
        spec: OVERSCROLL_BEHAVIOR_X,
        name: "overscroll-behavior-x",
        ty: ui_core::input::scroll::OverscrollBehavior,
        initial: ui_core::input::scroll::OverscrollBehavior::Auto,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Hit,
    }
    ScrollBehavior {
        field: scroll_behavior,
        spec: SCROLL_BEHAVIOR,
        name: "scroll-behavior",
        ty: ScrollBehaviorValue,
        initial: ScrollBehaviorValue::Auto,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Hit,
    }
    OverscrollBehaviorY {
        field: overscroll_behavior_y,
        spec: OVERSCROLL_BEHAVIOR_Y,
        name: "overscroll-behavior-y",
        ty: ui_core::input::scroll::OverscrollBehavior,
        initial: ui_core::input::scroll::OverscrollBehavior::Auto,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Hit,
    }
    Top {
        field: inset_top,
        spec: TOP,
        name: "top",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    Right {
        field: inset_right,
        spec: RIGHT,
        name: "right",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    Bottom {
        field: inset_bottom,
        spec: BOTTOM,
        name: "bottom",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    Left {
        field: inset_left,
        spec: LEFT,
        name: "left",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    AlignItems {
        field: align_items,
        spec: ALIGN_ITEMS,
        name: "align-items",
        ty: AlignItems,
        initial: AlignItems::Stretch,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    AlignSelf {
        field: align_self,
        spec: ALIGN_SELF,
        name: "align-self",
        ty: AlignSelf,
        initial: AlignSelf::Auto,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    JustifySelf {
        field: justify_self,
        spec: JUSTIFY_SELF,
        name: "justify-self",
        ty: AlignSelf,
        initial: AlignSelf::Auto,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    FlexGrow {
        field: flex_grow,
        spec: FLEX_GROW,
        name: "flex-grow",
        ty: GrowValue,
        initial: GrowValue::Never,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    FlexBasis {
        field: flex_basis,
        spec: FLEX_BASIS,
        name: "flex-basis",
        ty: SizeValue,
        specified: specified::Size,
        initial: SizeValue::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    FlexShrink {
        field: flex_shrink,
        spec: FLEX_SHRINK,
        name: "flex-shrink",
        ty: f32,
        initial: 1.0,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    RowGap {
        field: row_gap,
        spec: ROW_GAP,
        name: "row-gap",
        ty: f32,
        specified: specified::Length,
        initial: 0.0,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    ColumnGap {
        field: column_gap,
        spec: COLUMN_GAP,
        name: "column-gap",
        ty: f32,
        specified: specified::Length,
        initial: 0.0,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    JustifyContent {
        field: justify_content,
        spec: JUSTIFY_CONTENT,
        name: "justify-content",
        ty: JustifyContent,
        initial: JustifyContent::Normal,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    Width {
        field: width,
        spec: WIDTH,
        name: "width",
        ty: SizeValue,
        specified: specified::Size,
        initial: SizeValue::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    Height {
        field: height,
        spec: HEIGHT,
        name: "height",
        ty: SizeValue,
        specified: specified::Size,
        initial: SizeValue::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    InterpolateSize {
        field: interpolate_size,
        spec: INTERPOLATE_SIZE,
        name: "interpolate-size",
        ty: ui_core::layout::transition::InterpolateSize,
        initial: ui_core::layout::transition::InterpolateSize::NumericOnly,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    AspectRatio {
        field: aspect_ratio,
        spec: ASPECT_RATIO,
        name: "aspect-ratio",
        ty: AspectRatio,
        initial: AspectRatio::AUTO,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Layout,
    }
    MinWidth {
        field: min_width,
        spec: MIN_WIDTH,
        name: "min-width",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Px(0.0),
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    MinHeight {
        field: min_height,
        spec: MIN_HEIGHT,
        name: "min-height",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Px(0.0),
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    MaxWidth {
        field: max_width,
        spec: MAX_WIDTH,
        name: "max-width",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    MaxHeight {
        field: max_height,
        spec: MAX_HEIGHT,
        name: "max-height",
        ty: Len,
        specified: specified::LengthPercentage,
        initial: Len::Auto,
        inherited: false,
        animatable: true,
        paint: None,
        invalidates: Layout,
    }
    Cursor {
        field: cursor,
        spec: CURSOR,
        name: "cursor",
        ty: CursorShape,
        initial: CursorShape::Arrow,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Hit,
    }
    PointerEvents {
        field: pointer_events,
        spec: POINTER_EVENTS,
        name: "pointer-events",
        ty: PointerEvents,
        initial: PointerEvents::Auto,
        inherited: true,
        animatable: false,
        paint: None,
        invalidates: Hit,
    }
    TransitionProperty {
        field: transition_property,
        spec: TRANSITION_PROPERTY,
        name: "transition-property",
        ty: TransitionProperties,
        initial: TransitionProperties::all(),
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
    TransitionDuration {
        field: transition_duration,
        spec: TRANSITION_DURATION,
        name: "transition-duration",
        ty: TransitionTimes,
        initial: TransitionTimes::ZERO,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
    TransitionTimingFunction {
        field: transition_timing_function,
        spec: TRANSITION_TIMING_FUNCTION,
        name: "transition-timing-function",
        ty: TransitionEasings,
        initial: TransitionEasings::INITIAL,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
    TransitionDelay {
        field: transition_delay,
        spec: TRANSITION_DELAY,
        name: "transition-delay",
        ty: TransitionTimes,
        initial: TransitionTimes::ZERO,
        inherited: false,
        animatable: false,
        paint: None,
        invalidates: Paint,
    }
}
