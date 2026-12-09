//! The neutral bridge between the retained tree and a style resolver.
//!
//! `ui-core` owns the element tree and knows when a declaration changes. It does not
//! parse stylesheets or know what `@button` means. A layer above supplies a
//! [`StyleResolver`] that turns one element's facts, routed state and tree relations into
//! values on a [`StyleSink`]; the reconciler lowers that sink over the builder's groups
//! and then applies the inline declaration, so a builder statement wins.

use std::any::{Any, TypeId};
use std::rc::Rc;

use smallvec::SmallVec;

use crate::env::{Env, Props};
use crate::foundation::collections::FastMap;
use crate::foundation::cursor::CursorShape;
use crate::foundation::geom::{Color, Corners, Size};
use crate::foundation::id::Id;
use crate::layout::transition::LayoutTransitions;
use crate::reactive::anim::AnimSpec;
use crate::reactive::signal::{SharedSignals, Signal, SignalStamp};
use crate::render::paint::PaintTransitions;
use crate::text::{
    Family, Features, FontKerning, FontVariantCaps, FontVariantEastAsian, FontVariantLigatures,
    FontVariantNumeric, FontVariantPosition, LineHeight, LineLimit, TextAlign, TextDecoration,
    TextProperty, Variations, Weight, WhiteSpace,
};
use crate::text::{TextMetrics, TextTransitions};

mod decoration;
mod dependencies;
mod element;
mod relative;
use crate::view::{ControlState, StateSet};
pub use decoration::DecorationPropagation;
pub(crate) use decoration::{DecorationBinding, DecorationOrigin, DecorationState};
pub(crate) use dependencies::DisplayStyle;
pub use dependencies::{StyleDependencies, StyleProperty};
pub use element::{SelectorDependencies, SelectorReads, StyleElement, StyleTree, StyleTreeNode};
#[doc(hidden)]
pub use relative::{
    BoxSide, LengthMath, LengthMathOperation, RelativeCorners, RelativeEdges, RelativeGap,
    RelativeLengths, RelativeShadowLayer, RelativeShadows, RelativeSource, RelativeTransform,
    RelativeTransformOperation, RelativeTransformOrigin,
};

/// The style properties one element's groups consume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyleNeeds(u32);

impl StyleNeeds {
    pub const NONE: Self = Self(0);
    pub const INK: Self = Self(1 << 0);
    pub const FILL: Self = Self(1 << 1);
    pub const RADIUS: Self = Self(1 << 2);
    pub const OPACITY: Self = Self(1 << 3);
    pub const PADDING: Self = Self(1 << 4);
    pub const CURSOR: Self = Self(1 << 5);
    pub const POINTER_EVENTS: Self = Self(1 << 6);
    pub const TRANSITIONS: Self = Self(1 << 7);
    pub const MARGIN: Self = Self(1 << 8);
    pub const SIZE: Self = Self(1 << 9);
    pub const GAP: Self = Self(1 << 10);
    pub const ALIGN_ITEMS: Self = Self(1 << 11);
    pub const SELF_ALIGN: Self = Self(1 << 12);
    pub const PLACEMENT: Self = Self(1 << 13);
    pub const CLIP: Self = Self(1 << 14);
    pub const JUSTIFY_CONTENT: Self = Self(1 << 15);
    pub const TEXT: Self = Self(1 << 16);
    pub const BORDER: Self = Self(1 << 17);
    pub const SHADOW: Self = Self(1 << 18);
    pub const TRANSFORM: Self = Self(1 << 19);
    pub const OUTLINE: Self = Self(1 << 20);
    pub const VISIBILITY: Self = Self(1 << 21);
    pub const ALL: Self = Self(
        Self::INK.0
            | Self::FILL.0
            | Self::RADIUS.0
            | Self::OPACITY.0
            | Self::PADDING.0
            | Self::CURSOR.0
            | Self::POINTER_EVENTS.0
            | Self::TRANSITIONS.0
            | Self::MARGIN.0
            | Self::SIZE.0
            | Self::GAP.0
            | Self::ALIGN_ITEMS.0
            | Self::SELF_ALIGN.0
            | Self::PLACEMENT.0
            | Self::CLIP.0
            | Self::JUSTIFY_CONTENT.0
            | Self::TEXT.0
            | Self::BORDER.0
            | Self::SHADOW.0
            | Self::TRANSFORM.0
            | Self::OUTLINE.0
            | Self::VISIBILITY.0,
    );

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl Default for StyleNeeds {
    fn default() -> Self {
        Self::ALL
    }
}

/// Consumer-owned inputs attached to one node, never inherited from its parent.
#[derive(Clone, Default)]
pub struct StyleInputs {
    values: Option<Rc<StyleInputValues>>,
    pub(crate) states: StateInputs,
    sources: Vec<crate::Id>,
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct StateInputs {
    bindings: Vec<StateBinding>,
    state_overrides: ControlState,
}

#[derive(Clone)]
struct StateBinding {
    mask: ControlState,
    signal: Signal<bool>,
}

impl PartialEq for StateBinding {
    fn eq(&self, other: &Self) -> bool {
        self.mask == other.mask && self.signal == other.signal
    }
}

#[derive(Clone, Default)]
struct StyleInputValues {
    values: Props,
    signals: FastMap<TypeId, SignalStamp>,
}

enum StyleValue<T> {
    Fixed(T),
    Live(Signal<T>),
}

impl PartialEq for StyleInputs {
    fn eq(&self, other: &Self) -> bool {
        self.states == other.states && self.sources == other.sources && self.same_values(other)
    }
}

impl StyleInputs {
    pub(crate) fn same_values(&self, other: &Self) -> bool {
        match (&self.values, &other.values) {
            (None, None) => true,
            (Some(left), Some(right)) => Rc::ptr_eq(left, right),
            _ => false,
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_none() && self.states == StateInputs::default() && self.sources.is_empty()
    }

    /// Replace the fixed or live input belonging to `T`.
    pub fn set<T: 'static>(&mut self, value: T) {
        let values = Rc::make_mut(self.values.get_or_insert_with(Rc::default));
        values.values.set(StyleValue::Fixed(value));
        values.signals.remove(&TypeId::of::<StyleValue<T>>());
    }

    /// Replace the input belonging to `T` with a live cell.
    pub fn set_signal<T: 'static>(&mut self, signal: Signal<T>) {
        let values = Rc::make_mut(self.values.get_or_insert_with(Rc::default));
        values
            .signals
            .insert(TypeId::of::<StyleValue<T>>(), signal.stamp());
        values.values.set(StyleValue::Live(signal));
    }

    /// Read without subscribing a view build; retain live dependencies in `reads`.
    pub fn read<T: Clone + 'static>(&self, reads: &mut Vec<SignalStamp>) -> Option<T> {
        match self.values.as_ref()?.values.get::<StyleValue<T>>()? {
            StyleValue::Fixed(value) => Some(value.clone()),
            StyleValue::Live(signal) => {
                reads.push(signal.stamp());
                Some(signal.peek())
            }
        }
    }

    /// Read current input for post-resolve consumers without collecting style dependencies.
    pub fn peek<T: Clone + 'static>(&self) -> Option<T> {
        match self.values.as_ref()?.values.get::<StyleValue<T>>()? {
            StyleValue::Fixed(value) => Some(value.clone()),
            StyleValue::Live(signal) => Some(signal.peek()),
        }
    }

    #[cfg(test)]
    pub(crate) fn clear_state_signals(&mut self, mask: ControlState) {
        self.states.clear_state_signals(mask);
    }

    pub(crate) fn resolve_states(&self, states: ControlState) -> ControlState {
        self.states.resolve_states(states)
    }

    pub(crate) fn add_sources(&mut self, sources: &[crate::Id]) {
        self.sources.extend_from_slice(sources);
    }

    pub(crate) fn sources(
        &self,
        store: &SharedSignals,
        sources: &mut crate::foundation::collections::FastSet<crate::Id>,
    ) {
        sources.extend(self.sources.iter().copied());
        for binding in &self.states.bindings {
            sources.extend(binding.signal.stamp().source_in(store));
        }
        if let Some(values) = &self.values {
            for signal in values.signals.values() {
                sources.extend(signal.source_in(store));
            }
        }
    }

    pub(crate) fn overlay(&mut self, inputs: Self) {
        self.sources.extend(inputs.sources);
        self.states.overlay(inputs.states);
        let Some(upper) = inputs.values else {
            return;
        };
        let Some(lower) = &mut self.values else {
            self.values = Some(upper);
            return;
        };
        let lower = Rc::make_mut(lower);
        lower
            .signals
            .retain(|key, _| !upper.values.contains_type(*key));
        lower.values.absorb(&upper.values);
        lower.signals.extend(upper.signals.clone());
    }
}

impl StateInputs {
    pub(crate) fn set_state_signal(&mut self, mask: ControlState, signal: Signal<bool>) {
        self.clear_state_signals(mask);
        if !mask.is_empty() {
            self.bindings.push(StateBinding { mask, signal });
        }
    }

    pub(crate) fn clear_state_signals(&mut self, mask: ControlState) {
        self.state_overrides = self.state_overrides.union(mask);
        for binding in &mut self.bindings {
            binding.mask = binding.mask.without(mask);
        }
        self.bindings.retain(|binding| !binding.mask.is_empty());
    }

    pub(crate) fn clear_all_state_signals(&mut self) {
        self.clear_state_signals(
            ControlState::CHECKED
                .union(ControlState::SELECTED)
                .union(ControlState::INDETERMINATE)
                .union(ControlState::PLACEHOLDER_SHOWN),
        );
    }

    pub(crate) fn resolve_states(&self, mut states: ControlState) -> ControlState {
        for binding in &self.bindings {
            states = if binding.signal.peek() {
                states.union(binding.mask)
            } else {
                states.without(binding.mask)
            };
        }
        states
    }

    pub(crate) fn overlay_states(&self, lower: ControlState, upper: ControlState) -> ControlState {
        lower.without(self.state_overrides).union(upper)
    }

    pub(crate) fn overlay(&mut self, inputs: Self) {
        self.clear_state_signals(inputs.state_overrides);
        self.bindings.extend(inputs.bindings);
    }
}

/// One element's inputs for one resolve.
///
/// Structural traversal and selector reads share one immutable element cursor.
pub struct StyleInput<'a> {
    /// Presentation styles requested by the element's content implementation.
    pub parts: &'a [crate::content::StylePart],
    pub formatting: FormattingContext,
    /// This element's original builder declarations, before resolution or animation.
    pub authored: &'a AuthoredStyle,
    /// Inputs owned by this node, without inherited lookup.
    pub inputs: &'a StyleInputs,
    /// Live node inputs read by this resolve, separate from inherited providers.
    pub input_reads: &'a mut Vec<SignalStamp>,
    pub element: StyleElement<'a>,
    /// The environment captured where this element was declared, for provider values.
    pub env: Option<&'a std::sync::Arc<Env>>,
    /// The provider cells this resolve reads. The resolver pushes a stamp for each
    /// value it peeks; the record keeps them, so a later write names its readers.
    pub reads: &'a mut Vec<SignalStamp>,
    pub viewport: Size,
    /// The nearest ancestor's resolved value from this pass, `None` at the root.
    pub parent: Option<&'a Rc<dyn Any>>,
    /// The properties this element's groups read; the resolver lowers only these.
    pub needs: StyleNeeds,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormattingContext {
    pub atomic_inline: bool,
}

/// CSS-neutral builder inputs used to compute an element's effective style target.
///
/// These values come from declarations, never from displayed or inherited output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AuthoredStyle {
    pub text: TextStyleValues,
    pub color: Option<Color>,
    pub position: Option<crate::layout::Position>,
}

/// The text declarations a resolve states, lowered with the content rather than a group.
///
/// Font fields are inherited by CSS, so a leaf receives the parent's values in its own
/// computed style; a field the element or a nearer rule did not state is `None` here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextStyleValues {
    pub overflow_wrap: Option<crate::text::OverflowWrap>,
    pub size: Option<f32>,
    pub weight: Option<Weight>,
    pub italic: Option<bool>,
    pub family: Option<Family>,
    pub variations: Option<Variations>,
    pub features: Option<Features>,
    pub kerning: Option<FontKerning>,
    pub font_variant_ligatures: Option<FontVariantLigatures>,
    pub font_variant_caps: Option<FontVariantCaps>,
    pub font_variant_numeric: Option<FontVariantNumeric>,
    pub font_variant_east_asian: Option<FontVariantEastAsian>,
    pub font_variant_position: Option<FontVariantPosition>,
    pub letter_spacing: Option<f32>,
    pub word_spacing: Option<f32>,
    pub line_height: Option<LineHeight>,
    pub align: Option<TextAlign>,
    pub indent: Option<f32>,
    pub line_limit: Option<LineLimit>,
    pub white_space: Option<WhiteSpace>,
    pub decoration: Option<std::sync::Arc<[TextDecoration]>>,
}

impl TextStyleValues {
    pub(crate) fn overlay(&mut self, upper: &Self) {
        macro_rules! overlay {
            ($($field:ident),* $(,)?) => {$(
                if upper.$field.is_some() {
                    self.$field = upper.$field.clone();
                }
            )*};
        }
        overlay!(
            overflow_wrap,
            size,
            weight,
            italic,
            family,
            variations,
            features,
            kerning,
            font_variant_ligatures,
            font_variant_caps,
            font_variant_numeric,
            font_variant_east_asian,
            font_variant_position,
            letter_spacing,
            word_spacing,
            line_height,
            align,
            indent,
            line_limit,
            white_space,
            decoration
        );
    }

    /// The declared metrics with the animated values a leg currently displays.
    pub(crate) fn with_metrics(mut self, metrics: TextMetrics) -> Self {
        if metrics.size.is_some() {
            self.size = metrics.size;
        }
        if metrics.weight.is_some() {
            self.weight = metrics.weight;
        }
        if metrics.letter_spacing.is_some() {
            self.letter_spacing = metrics.letter_spacing;
        }
        if metrics.word_spacing.is_some() {
            self.word_spacing = metrics.word_spacing;
        }
        if metrics.line_height.is_some() {
            self.line_height = metrics.line_height;
        }
        if metrics.indent.is_some() {
            self.indent = metrics.indent;
        }
        self
    }
}

/// The values one resolve lowers into an element.
///
/// A setter states only what the sheet resolved; an unset value leaves the builder's
/// group alone. Ink is applied with the content, after the inline declaration has been
/// folded, so its source order is the same as the other properties'.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleSink {
    pub(crate) parts: Vec<crate::content::PartStyle>,
    pub(crate) decoration_propagation: Option<DecorationPropagation>,
    pub(crate) relative: Option<Box<RelativeLengths>>,
    pub(crate) text: TextStyleValues,
    pub(crate) ink: Option<Color>,
    /// CSS `visibility`; `Some(false)` hides this element's own paint.
    pub(crate) visible: Option<bool>,
    /// A declared outline: `Some` paints the outer ring, `None` clears the builder's.
    pub(crate) outline: Option<Option<(Color, f32)>>,
    pub(crate) outline_style: Option<crate::render::draw::StrokeStyle>,
    pub(crate) outline_offset: Option<f32>,
    pub(crate) fill: Option<Color>,
    /// A declared background image: `Some(None)` clears the builder's gradient.
    pub(crate) background_image: Option<Option<crate::render::draw::Gradient>>,
    pub(crate) radius: Option<Corners>,
    pub(crate) opacity: Option<f32>,
    pub(crate) transform: Option<crate::render::transform::TransformList>,
    pub(crate) transform_origin: Option<crate::render::transform::TransformOrigin>,
    pub(crate) box_sizing: Option<crate::layout::BoxSizing>,
    pub(crate) padding: Option<crate::layout::LenInsets>,
    /// A declared border: `Some` reserves width and paints it, `None` clears both.
    pub(crate) border: Option<Option<(Color, f32)>>,
    pub(crate) border_style: Option<crate::render::draw::StrokeStyle>,
    /// A declared shadow: `Some` paints the given cast, `None` clears the builder's.
    pub(crate) shadow: Option<Option<crate::render::paint::ShadowList>>,
    pub(crate) margin: Option<crate::layout::LenInsets>,
    pub(crate) row_gap: Option<f32>,
    pub(crate) column_gap: Option<f32>,
    pub(crate) justify_content: Option<crate::layout::JustifyContent>,
    pub(crate) cross_align: Option<f32>,
    pub(crate) cross_pos: Option<f32>,
    pub(crate) cross_baseline: Option<bool>,
    pub(crate) self_align: Option<crate::layout::Align>,
    pub(crate) self_justify: Option<crate::layout::Align>,
    pub(crate) grow_x: Option<crate::layout::Grow>,
    pub(crate) grow_y: Option<crate::layout::Grow>,
    pub(crate) flex_basis: Option<crate::layout::Len>,
    pub(crate) flex_shrink: Option<f32>,
    pub(crate) position: Option<crate::layout::Position>,
    pub(crate) inset: Option<crate::layout::LenInsets>,
    pub(crate) z: Option<i32>,
    pub(crate) overflow_x: Option<crate::layout::Overflow>,
    pub(crate) overflow_y: Option<crate::layout::Overflow>,
    pub(crate) scroll_behavior: Option<crate::input::scroll::ScrollBehavior>,
    pub(crate) overscroll_x: Option<crate::input::scroll::OverscrollBehavior>,
    pub(crate) overscroll_y: Option<crate::input::scroll::OverscrollBehavior>,
    pub(crate) cursor: Option<CursorShape>,
    pub(crate) pointer_events: Option<bool>,
    pub(crate) transitions: Option<Rc<PaintTransitions>>,
    pub(crate) text_transitions: Option<Rc<TextTransitions>>,
    pub(crate) layout_transitions: Option<Rc<LayoutTransitions>>,
    pub(crate) dependencies: StyleDependencies,
    pub(crate) width: Option<crate::layout::AxisSize>,
    pub(crate) height: Option<crate::layout::AxisSize>,
    /// `Some(None)` clears the builder's ratio (`aspect-ratio: auto`).
    pub(crate) aspect_ratio: Option<Option<f32>>,
    pub(crate) interpolate_size: Option<crate::layout::transition::InterpolateSize>,
    pub(crate) min_width: Option<crate::layout::Len>,
    pub(crate) min_height: Option<crate::layout::Len>,
    pub(crate) max_width: Option<crate::layout::Len>,
    pub(crate) max_height: Option<crate::layout::Len>,
}

impl StyleSink {
    pub fn content_part(&mut self, id: Id, style: crate::content::ContentStyle) {
        if let Some(part) = self.parts.iter_mut().find(|part| part.id == id) {
            part.style = style;
        } else {
            self.parts.push(crate::content::PartStyle { id, style });
        }
    }

    pub fn content_style(&self) -> crate::content::ContentStyle {
        crate::content::ContentStyle {
            text: self.text.clone(),
            ink: self.ink,
            opacity: self.opacity,
            dependencies: self.dependencies,
            relative: self.relative.clone(),
        }
    }
    pub(crate) fn overlay(&mut self, upper: &Self) {
        self.text.overlay(&upper.text);
        for part in &upper.parts {
            self.content_part(part.id, part.style.clone());
        }
        macro_rules! overlay {
            ($($field:ident),* $(,)?) => {$(
                if upper.$field.is_some() {
                    self.$field = upper.$field.clone();
                }
            )*};
        }
        overlay!(
            ink,
            visible,
            outline,
            outline_style,
            outline_offset,
            fill,
            background_image,
            radius,
            opacity,
            transform,
            transform_origin,
            box_sizing,
            padding,
            border,
            border_style,
            shadow,
            margin,
            row_gap,
            column_gap,
            justify_content,
            cross_align,
            cross_pos,
            cross_baseline,
            self_align,
            self_justify,
            grow_x,
            grow_y,
            flex_basis,
            flex_shrink,
            position,
            inset,
            z,
            overflow_x,
            overflow_y,
            scroll_behavior,
            overscroll_x,
            overscroll_y,
            cursor,
            pointer_events,
            layout_transitions,
            width,
            height,
            aspect_ratio,
            interpolate_size,
            min_width,
            min_height,
            max_width,
            max_height
        );
        if let Some(transitions) = &upper.transitions {
            let lower = Rc::make_mut(
                self.transitions
                    .get_or_insert_with(|| Rc::new(PaintTransitions::NONE)),
            );
            for property in crate::render::paint::PaintProperty::ALL {
                if let Some(spec) = transitions.get(property) {
                    lower.set(property, spec);
                }
            }
        }
        if let Some(transitions) = &upper.text_transitions {
            let lower = Rc::make_mut(
                self.text_transitions
                    .get_or_insert_with(|| Rc::new(TextTransitions::NONE)),
            );
            for property in TextProperty::ALL {
                if let Some(spec) = transitions.get(property) {
                    lower.set(property, spec);
                }
            }
        }
    }

    pub fn decoration_propagation(&mut self, propagation: DecorationPropagation) {
        self.decoration_propagation = Some(propagation);
    }

    pub fn font_size(&mut self, size: f32) {
        self.text.size = Some(size);
    }

    pub fn dependencies(&mut self, dependencies: StyleDependencies) {
        self.dependencies = dependencies;
    }

    #[doc(hidden)]
    pub fn relative_lengths(&mut self, lengths: Option<Box<RelativeLengths>>) {
        self.relative = lengths;
    }

    pub fn text_transitions(&mut self, transitions: TextTransitions) {
        self.text_transitions = Some(Rc::new(transitions));
    }

    pub fn layout_transitions(&mut self, transitions: LayoutTransitions) {
        self.layout_transitions = Some(Rc::new(transitions));
    }

    pub fn font_weight(&mut self, weight: Weight) {
        self.text.weight = Some(weight);
    }

    pub fn font_style(&mut self, italic: bool) {
        self.text.italic = Some(italic);
    }

    pub fn font_family(&mut self, family: impl Into<Family>) {
        self.text.family = Some(family.into());
    }

    pub fn font_variation_settings(&mut self, variations: Variations) {
        self.text.variations = Some(variations);
    }

    pub fn font_feature_settings(&mut self, features: Features) {
        self.text.features = Some(features);
    }

    pub fn font_kerning(&mut self, kerning: FontKerning) {
        self.text.kerning = Some(kerning);
    }

    pub fn font_variant_ligatures(&mut self, ligatures: FontVariantLigatures) {
        self.text.font_variant_ligatures = Some(ligatures);
    }

    pub fn font_variant_caps(&mut self, caps: FontVariantCaps) {
        self.text.font_variant_caps = Some(caps);
    }

    pub fn font_variant_numeric(&mut self, numeric: FontVariantNumeric) {
        self.text.font_variant_numeric = Some(numeric);
    }

    pub fn font_variant_east_asian(&mut self, east_asian: FontVariantEastAsian) {
        self.text.font_variant_east_asian = Some(east_asian);
    }

    pub fn font_variant_position(&mut self, position: FontVariantPosition) {
        self.text.font_variant_position = Some(position);
    }

    pub fn letter_spacing(&mut self, spacing: f32) {
        self.text.letter_spacing = Some(spacing);
    }

    pub fn word_spacing(&mut self, spacing: f32) {
        self.text.word_spacing = Some(spacing);
    }

    pub fn line_height(&mut self, height: LineHeight) {
        self.text.line_height = Some(height);
    }

    pub fn text_align(&mut self, align: TextAlign) {
        self.text.align = Some(align);
    }

    pub fn text_indent(&mut self, indent: f32) {
        self.text.indent = Some(indent);
    }

    pub fn line_limit(&mut self, limit: LineLimit) {
        self.text.line_limit = Some(limit);
    }

    pub fn white_space(&mut self, white_space: WhiteSpace) {
        self.text.white_space = Some(white_space);
    }

    pub fn overflow_wrap(&mut self, overflow_wrap: crate::text::OverflowWrap) {
        self.text.overflow_wrap = Some(overflow_wrap);
    }

    pub fn text_decorations(&mut self, decorations: std::sync::Arc<[TextDecoration]>) {
        self.text.decoration = Some(decorations);
    }

    pub fn ink(&mut self, color: Color) {
        self.ink = Some(color);
    }

    pub fn visible(&mut self, visible: bool) {
        self.visible = Some(visible);
    }

    pub fn border_current_color(&mut self) {
        self.dependencies
            .set_current_color(crate::render::paint::PaintProperty::BorderColor, true);
    }

    pub fn outline(&mut self, outline: Option<(Color, f32)>) {
        self.outline = Some(outline);
    }

    pub fn outline_current_color(&mut self) {
        self.dependencies
            .set_current_color(crate::render::paint::PaintProperty::OutlineColor, true);
    }

    pub fn outline_style(&mut self, style: crate::render::draw::StrokeStyle) {
        self.outline_style = Some(style);
    }

    pub fn outline_offset(&mut self, offset: f32) {
        self.outline_offset = Some(offset);
    }

    pub fn fill(&mut self, color: Color) {
        self.fill = Some(color);
    }

    /// `background-image`: `None` is `none`, which clears a builder's gradient.
    pub fn background_image(&mut self, gradient: Option<crate::render::draw::Gradient>) {
        self.background_image = Some(gradient);
    }

    pub fn radius(&mut self, corners: Corners) {
        self.radius = Some(corners);
    }

    /// CSS clamps opacity; the engine composites a 0..=1 factor.
    pub fn opacity(&mut self, opacity: f32) {
        self.opacity = Some(opacity.clamp(0.0, 1.0));
    }

    pub fn transform(&mut self, transform: crate::render::transform::TransformList) {
        self.transform = Some(transform);
    }

    pub fn transform_origin(&mut self, origin: crate::render::transform::TransformOrigin) {
        self.transform_origin = Some(origin);
    }

    pub fn padding(&mut self, padding: impl Into<crate::layout::LenInsets>) {
        self.padding = Some(padding.into());
    }

    pub fn box_sizing(&mut self, sizing: crate::layout::BoxSizing) {
        self.box_sizing = Some(sizing);
    }

    pub fn border(&mut self, border: Option<(Color, f32)>) {
        self.border = Some(border);
    }

    pub fn border_style(&mut self, style: crate::render::draw::StrokeStyle) {
        self.border_style = Some(style);
    }

    pub fn shadow(&mut self, shadow: Option<crate::tree::ShadowSpec>) {
        self.shadows(shadow.map(Into::into));
    }

    pub fn shadows(&mut self, shadows: Option<crate::render::paint::ShadowList>) {
        self.shadow = Some(shadows);
    }

    pub fn margin(&mut self, margin: impl Into<crate::layout::LenInsets>) {
        self.margin = Some(margin.into());
    }

    pub fn row_gap(&mut self, gap: f32) {
        self.row_gap = Some(gap);
    }

    pub fn column_gap(&mut self, gap: f32) {
        self.column_gap = Some(gap);
    }

    pub fn justify_content(&mut self, justify: crate::layout::JustifyContent) {
        self.justify_content = Some(justify);
    }

    /// Share of the cross-axis space a child takes: 0 hugs, 1 stretches.
    pub fn cross_align(&mut self, align: f32) {
        self.cross_align = Some(align);
    }

    /// Where a child sits in the cross-axis slack it did not take.
    pub fn cross_pos(&mut self, position: f32) {
        self.cross_pos = Some(position);
    }

    pub fn cross_baseline(&mut self, on: bool) {
        self.cross_baseline = Some(on);
    }

    pub fn self_align(&mut self, align: crate::layout::Align) {
        self.self_align = Some(align);
    }

    pub fn self_justify(&mut self, align: crate::layout::Align) {
        self.self_justify = Some(align);
    }

    pub fn grow_x(&mut self, grow: crate::layout::Grow) {
        self.grow_x = Some(grow);
    }

    pub fn grow_y(&mut self, grow: crate::layout::Grow) {
        self.grow_y = Some(grow);
    }

    /// The flex base size; `auto` and `fit-content` state no basis of their own.
    pub fn flex_basis(&mut self, basis: crate::layout::Len) {
        self.flex_basis = Some(basis);
    }

    pub fn flex_shrink(&mut self, shrink: f32) {
        self.flex_shrink = Some(shrink.max(0.0));
    }

    pub fn position(&mut self, position: crate::layout::Position) {
        self.position = Some(position);
    }

    /// Placement insets; an [`crate::layout::Len::Auto`] side leaves the builder's side.
    pub fn inset(&mut self, inset: crate::layout::LenInsets) {
        self.inset = Some(inset);
    }

    pub fn z(&mut self, z: i32) {
        self.z = Some(z);
    }

    /// One axis of `overflow`; the caller maps keywords before it gets here.
    pub fn overflow_x(&mut self, overflow: crate::layout::Overflow) {
        self.overflow_x = Some(overflow);
    }

    pub fn overflow_y(&mut self, overflow: crate::layout::Overflow) {
        self.overflow_y = Some(overflow);
    }

    pub fn scroll_behavior(&mut self, behavior: crate::input::scroll::ScrollBehavior) {
        self.scroll_behavior = Some(behavior);
    }

    pub fn overscroll_behavior_x(&mut self, behavior: crate::input::scroll::OverscrollBehavior) {
        self.overscroll_x = Some(behavior);
    }

    pub fn overscroll_behavior_y(&mut self, behavior: crate::input::scroll::OverscrollBehavior) {
        self.overscroll_y = Some(behavior);
    }

    pub fn cursor(&mut self, cursor: CursorShape) {
        self.cursor = Some(cursor);
    }

    /// `pointer-events: none` lets the pointer through this element.
    pub fn pointer_events(&mut self, pass_through: bool) {
        self.pointer_events = Some(pass_through);
    }

    pub fn transitions(&mut self, transitions: PaintTransitions) {
        self.transitions = Some(Rc::new(transitions));
    }

    /// The text declarations the resolve lowered.
    pub fn text_style(&self) -> TextStyleValues {
        self.text.clone()
    }

    /// The clock a lowered transition list gives one text metric, if it names one.
    pub fn text_clock(&self, property: TextProperty) -> Option<AnimSpec> {
        self.text_transitions
            .as_ref()
            .and_then(|list| list.get(property))
    }

    pub fn width(&mut self, size: crate::layout::AxisSize) {
        self.width = Some(size);
    }

    pub fn height(&mut self, size: crate::layout::AxisSize) {
        self.height = Some(size);
    }

    pub fn aspect_ratio(&mut self, ratio: Option<f32>) {
        self.aspect_ratio = Some(ratio);
    }

    pub fn interpolate_size(&mut self, value: crate::layout::transition::InterpolateSize) {
        self.interpolate_size = Some(value);
    }

    pub fn min_width(&mut self, min: crate::layout::Len) {
        self.min_width = Some(min);
    }

    pub fn min_height(&mut self, min: crate::layout::Len) {
        self.min_height = Some(min);
    }

    pub fn max_width(&mut self, max: crate::layout::Len) {
        self.max_width = Some(max);
    }

    pub fn max_height(&mut self, max: crate::layout::Len) {
        self.max_height = Some(max);
    }
}

/// Lower one sink over an element the pass has already reset to the builder's groups.
pub(crate) fn lower(element: &mut crate::tree::element::ElementData, sink: &StyleSink) {
    element.decoration_propagation = sink.decoration_propagation.clone();
    element.relative = sink.relative.clone();
    element.text = sink.text.clone();
    element.dependencies = sink.dependencies;
    lower_properties(element, sink);
}

pub(crate) fn lower_properties(element: &mut crate::tree::element::ElementData, sink: &StyleSink) {
    if let Some(value) = sink.interpolate_size {
        element.layout.interpolate_size = value;
    }
    if let Some(transitions) = &sink.text_transitions {
        element.paint.text_transitions = **transitions;
    }
    if let Some(transitions) = &sink.layout_transitions {
        element.layout.transitions = **transitions;
    }
    if let Some(color) = sink.ink {
        element.paint.color = Some(color);
    }
    if let Some(visible) = sink.visible {
        element.paint.hidden = !visible;
    }
    if let Some(fill) = sink.fill
        && let crate::render::draw::Shape::Box { fill: painted, .. } =
            crate::tree::element::box_shape(&mut element.paint.shapes)
    {
        *painted = fill;
    }
    if let Some(image) = sink.background_image
        && let crate::render::draw::Shape::Box {
            gradient: painted, ..
        } = crate::tree::element::box_shape(&mut element.paint.shapes)
    {
        *painted = image;
    }
    if let Some(corners) = sink.radius
        && let crate::render::draw::Shape::Box {
            corners: painted, ..
        } = crate::tree::element::box_shape(&mut element.paint.shapes)
    {
        *painted = corners;
    }
    if let Some(opacity) = sink.opacity {
        element.paint.values.opacity = Some(opacity);
    }
    if let Some(transform) = &sink.transform {
        element.paint.transform = transform.clone();
    }
    if let Some(origin) = &sink.transform_origin {
        element.paint.transform_origin = origin.clone();
    }
    if let Some(sizing) = sink.box_sizing {
        element.layout.box_model.sizing = sizing;
    }
    if let Some(padding) = sink.padding.clone() {
        element.layout.box_model.padding = padding;
    }
    if let Some(border) = sink.border {
        element.layout.box_model.border =
            crate::foundation::geom::Insets::all(border.map_or(0.0, |(_, width)| width));
        if let crate::render::draw::Shape::Box {
            border: painted, ..
        } = crate::tree::element::box_shape(&mut element.paint.shapes)
        {
            *painted = border;
        }
    }
    if let Some(style) = sink.border_style {
        element.paint.border_style = style;
    }
    if let Some(outline) = sink.outline {
        element.paint.outline = outline;
    }
    if let Some(style) = sink.outline_style {
        element.paint.outline_style = style;
    }
    if let Some(offset) = sink.outline_offset {
        element.paint.outline_offset = offset;
    }
    if let Some(shadow) = &sink.shadow
        && let crate::render::draw::Shape::Box {
            shadow: painted, ..
        } = crate::tree::element::box_shape(&mut element.paint.shapes)
    {
        *painted = shadow.clone();
    }
    if let Some(margin) = sink.margin.clone() {
        element.layout.box_model.margin = margin;
    }
    if let Some(gap) = sink.row_gap {
        element.layout.row_gap = gap;
    }
    if let Some(gap) = sink.column_gap {
        element.layout.column_gap = gap;
    }
    if let Some(justify) = sink.justify_content {
        element.layout.justify_content = justify;
    }
    if let Some(align) = sink.cross_align {
        element.layout.cross_align = align;
    }
    if let Some(position) = sink.cross_pos {
        element.layout.cross_pos = position;
    }
    if let Some(baseline) = sink.cross_baseline {
        element.layout.cross_baseline = baseline;
    }
    if let Some(align) = sink.self_align {
        element.layout.grid.align = Some(align);
    }
    if let Some(align) = sink.self_justify {
        element.layout.grid.justify = Some(align);
    }
    if let Some(grow) = sink.grow_x {
        element.layout.style_grow_x = grow;
    }
    if let Some(grow) = sink.grow_y {
        element.layout.style_grow_y = grow;
    }
    if let Some(basis) = sink.flex_basis.clone() {
        element.layout.flex_basis = Some(basis);
    }
    if let Some(shrink) = sink.flex_shrink {
        element.layout.flex_shrink = Some(shrink);
    }
    if let Some(position) = sink.position {
        element.layout.placement.position = position;
    }
    if let Some(z) = sink.z {
        element.layout.placement.z = z;
    }
    if let Some(inset) = sink.inset.clone() {
        for (side, value) in [
            (&mut element.layout.placement.inset.left, inset.left),
            (&mut element.layout.placement.inset.top, inset.top),
            (&mut element.layout.placement.inset.right, inset.right),
            (&mut element.layout.placement.inset.bottom, inset.bottom),
        ] {
            if value != crate::layout::Len::Auto {
                *side = value;
            }
        }
    }
    if let Some(overflow) = sink.overflow_x {
        element.layout.clip.x = overflow;
    }
    if let Some(overflow) = sink.overflow_y {
        element.layout.clip.y = overflow;
    }
    if let Some(cursor) = sink.cursor {
        element.interaction.cursor = Some(cursor);
    }
    if let Some(behavior) = sink.scroll_behavior {
        element.interaction.scroll_behavior = behavior;
    }
    if let Some(behavior) = sink.overscroll_x {
        element.interaction.overscroll_x = behavior;
    }
    if let Some(behavior) = sink.overscroll_y {
        element.interaction.overscroll_y = behavior;
    }
    if let Some(pass_through) = sink.pointer_events {
        let bit = crate::input::sense::Sense::PASS_THROUGH.bits();
        let bits = element.interaction.sense.bits();
        element.interaction.sense = crate::input::sense::Sense::from_bits(if pass_through {
            bits | bit
        } else {
            bits & !bit
        });
    }
    if let Some(transitions) = &sink.transitions {
        element.paint.transitions = **transitions;
    }
    if let Some(width) = sink.width.clone() {
        overlay_axis(&mut element.layout.size_class.width, width);
    }
    if let Some(height) = sink.height.clone() {
        overlay_axis(&mut element.layout.size_class.height, height);
    }
    if let Some(ratio) = sink.aspect_ratio {
        element.layout.aspect_ratio = ratio;
    }
    if let Some(min) = sink.min_width.clone() {
        element.layout.size_class.width.min = min;
        element.layout.size_class.width.min_stated = true;
    }
    if let Some(min) = sink.min_height.clone() {
        element.layout.size_class.height.min = min;
        element.layout.size_class.height.min_stated = true;
    }
    if let Some(max) = sink.max_width.clone() {
        element.layout.size_class.width.max = max;
    }
    if let Some(max) = sink.max_height.clone() {
        element.layout.size_class.height.max = max;
    }
}

/// A later declaration of `width` does not clear `min-width` or `max-width`.
fn overlay_axis(current: &mut crate::layout::AxisSize, incoming: crate::layout::AxisSize) {
    if incoming.min_stated || !current.min_stated {
        current.min = incoming.min;
        current.min_stated = incoming.min_stated;
    }
    if !matches!(incoming.max, crate::layout::Len::Auto) {
        current.max = incoming.max;
    }
    current.hint = incoming.hint;
    current.sizing = incoming.sizing;
}

/// Resolves sheet declarations for one element.
///
/// An implementation may use any subset of the facts a [`StyleInput`] carries; it
/// writes only the properties it resolves into `sink`. The returned value is this
/// element's resolved style, which its children read as their parent. Returning the
/// parent's value unchanged when this element's computed style equals it lets a
/// uniform subtree share one snapshot, so its descendants need not cascade again.
pub trait StyleResolver {
    /// Resolve one element's values into `sink`.
    fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn Any>;
}

/// The resolver installed for the current frame, shared with every reborrow of `Cx`.
pub type SharedStyleResolver = Rc<dyn StyleResolver>;

/// The style state one retained node keeps between passes.
pub(crate) struct StyleRecord {
    pub(crate) selectors: SelectorDependencies,
    pub(crate) formatting: FormattingContext,
    pub(crate) inputs: SmallVec<[SignalStamp; 2]>,
    /// This element's resolved style, which its children read as their parent.
    pub(crate) resolved: Rc<dyn Any>,
    /// The parent snapshot the last resolve read. Identity comparison tells the pass
    /// whether an unchanged element still cascades onto the same inheritance input.
    pub(crate) parent: Option<Rc<dyn Any>>,
    /// The routed state the last resolve read; a difference rematches the subtree.
    pub(crate) state: StateSet,
    /// The provider values the last resolve read, for comparing versions.
    pub(crate) providers: SmallVec<[SignalStamp; 4]>,
    /// What the last resolve lowered, so a node whose only input moved can fold
    /// again without a selector match.
    pub(crate) lowered: StyleSink,
}

/// Why a retained node must style again this pass, set by the structural diff.
///
/// The engine records facts, never what the resolver would decide: the router, the
/// element diff and provider writes raise these marks, and the pass clears them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Restyle {
    /// Nothing the element stated moved.
    #[default]
    None,
    /// Only the element's own declaration or content moved: fold it again, with no
    /// selector match.
    Lower,
    Recascade,
    /// Facts, stylesheet or structure changed: match the element and its subtree.
    Match,
}

#[cfg(test)]
mod tests {
    use super::overlay_axis;
    use crate::layout::{AxisSize, Len};

    #[test]
    fn a_width_overlay_keeps_a_declared_minimum_and_maximum() {
        let mut current = AxisSize::fixed(40.0);
        current.min = Len::Px(0.0);
        current.min_stated = true;
        current.max = Len::Px(560.0);

        overlay_axis(&mut current, AxisSize::fill(0.0, 0.0));

        assert_eq!(current.min, Len::Px(0.0));
        assert!(current.min_stated);
        assert_eq!(current.max, Len::Px(560.0));
    }
}
