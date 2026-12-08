//! The resolved values a declaration list hands to a `Decl` or a style sink.

use ui_core::layout::{Len, LenInsets, Position};
use ui_core::style::{RelativeLengths, StyleDependencies, StyleNeeds};
use ui_core::text::{
    DecorationLines, Features, FontKerning, FontStyle, FontVariantCaps, FontVariantEastAsian,
    FontVariantLigatures, FontVariantNumeric, FontVariantPosition, LineHeight, LineLimit,
    TextAlign, TextDecoration, TextDecorationStyle, TextStyle, Variations, Weight, WhiteSpace,
};
use ui_core::{Color, Corners, CursorShape, Decl, Sense};

use crate::property::{
    AlignItems, AlignSelf, BackgroundImage, BorderStyle, BoxShadow, Declaration, PointerEvents,
    ShadowLayer,
};
use crate::transition::{
    TransitionComponents, TransitionEasings, TransitionList, TransitionProperties, TransitionTimes,
};
use crate::variable::VariableSet;

fn stroke_style(style: BorderStyle) -> ui_core::render::draw::StrokeStyle {
    match style {
        BorderStyle::None | BorderStyle::Solid => ui_core::render::draw::StrokeStyle::Solid,
        BorderStyle::Dashed => ui_core::render::draw::StrokeStyle::Dashed,
        BorderStyle::Dotted => ui_core::render::draw::StrokeStyle::Dotted,
    }
}

/// The properties one style source declares, already resolved.
///
/// A field is `None` when no declaration set it, and lowering leaves whatever the
/// control's own `Decl` says. A total computed style needs the engine's defaults as
/// the lowest cascade origin; that origin is not part of this milestone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComputedStyle {
    pub formatting: ui_core::style::FormattingContext,
    pub context: ComputedContext,
    pub custom_properties: crate::custom::ComputedCustomProperties,
    pub(crate) relative: RelativeLengths,
    pub background_color: Option<Color>,
    pub background_image: Option<BackgroundImage>,
    /// The ink text is drawn in; it inherits, so a body colour reaches descendant text.
    pub color: Option<Color>,
    pub dependencies: StyleDependencies,
    pub font_size: Option<f32>,
    pub font_weight: Option<Weight>,
    pub font_style: Option<FontStyle>,
    pub font_family: Option<ui_core::text::Family>,
    pub font_variation_settings: Option<Variations>,
    pub font_feature_settings: Option<Features>,
    pub font_kerning: Option<FontKerning>,
    pub font_variant_ligatures: Option<FontVariantLigatures>,
    pub font_variant_caps: Option<FontVariantCaps>,
    pub font_variant_numeric: Option<FontVariantNumeric>,
    pub font_variant_east_asian: Option<FontVariantEastAsian>,
    pub font_variant_position: Option<FontVariantPosition>,
    pub letter_spacing: Option<f32>,
    pub word_spacing: Option<f32>,
    pub line_height: Option<LineHeight>,
    pub text_align: Option<TextAlign>,
    pub text_indent: Option<f32>,
    pub line_clamp: Option<LineLimit>,
    pub white_space: Option<WhiteSpace>,
    pub overflow_wrap: Option<ui_core::text::OverflowWrap>,
    pub text_decoration_line: Option<DecorationLines>,
    pub text_decoration_style: Option<TextDecorationStyle>,
    /// The lines this element and its ancestors propagate to descendant text.
    pub text_decoration_effective: std::sync::Arc<[TextDecoration]>,
    pub border_radius: Option<Corners>,
    pub border_width: Option<f32>,
    pub border_style: Option<BorderStyle>,
    pub border_color: Option<crate::value::ColorValue>,
    pub outline_width: Option<f32>,
    pub outline_style: Option<BorderStyle>,
    pub outline_color: Option<crate::value::ColorValue>,
    pub outline_offset: Option<f32>,
    pub box_shadow: Option<BoxShadow>,
    pub opacity: Option<f32>,
    pub visibility: Option<crate::property::Visibility>,
    pub padding: Option<LenInsets>,
    pub box_sizing: Option<ui_core::layout::BoxSizing>,
    pub transform: Option<ui_core::render::transform::TransformList>,
    pub transform_origin: Option<ui_core::render::transform::TransformOrigin>,
    pub margin: Option<LenInsets>,
    pub align_items: Option<AlignItems>,
    pub align_self: Option<AlignSelf>,
    pub justify_self: Option<AlignSelf>,
    pub flex_grow: Option<crate::value::GrowValue>,
    pub flex_basis: Option<crate::value::SizeValue>,
    pub row_gap: Option<f32>,
    pub column_gap: Option<f32>,
    pub justify_content: Option<ui_core::layout::JustifyContent>,
    pub width: Option<crate::value::SizeValue>,
    pub height: Option<crate::value::SizeValue>,
    pub aspect_ratio: Option<crate::property::AspectRatio>,
    pub interpolate_size: Option<ui_core::layout::transition::InterpolateSize>,
    pub min_width: Option<ui_core::layout::Len>,
    pub min_height: Option<ui_core::layout::Len>,
    pub max_width: Option<ui_core::layout::Len>,
    pub max_height: Option<ui_core::layout::Len>,
    pub inset_left: Option<Len>,
    pub inset_top: Option<Len>,
    pub inset_right: Option<Len>,
    pub inset_bottom: Option<Len>,
    pub position: Option<Position>,
    pub z_index: Option<i32>,
    pub overflow_x: Option<crate::property::OverflowValue>,
    pub overflow_y: Option<crate::property::OverflowValue>,
    pub scroll_behavior: Option<crate::property::ScrollBehaviorValue>,
    pub overscroll_behavior_x: Option<ui_core::input::scroll::OverscrollBehavior>,
    pub overscroll_behavior_y: Option<ui_core::input::scroll::OverscrollBehavior>,
    pub flex_shrink: Option<f32>,
    pub cursor: Option<CursorShape>,
    pub pointer_events: Option<PointerEvents>,
    pub transition_property: Option<TransitionProperties>,
    pub transition_duration: Option<TransitionTimes>,
    pub transition_timing_function: Option<TransitionEasings>,
    pub transition_delay: Option<TransitionTimes>,
}

impl ComputedStyle {
    /// The four edge longhands as one inset, or `None` when no declaration set one.
    ///
    /// Resolution writes the edges in source order, so a longhand after a shorthand
    /// overrides exactly that edge.
    pub fn inset(&self) -> Option<LenInsets> {
        if self.inset_left.is_none()
            && self.inset_top.is_none()
            && self.inset_right.is_none()
            && self.inset_bottom.is_none()
        {
            return None;
        }
        Some(LenInsets::new(
            self.inset_left.clone().unwrap_or(Len::Auto),
            self.inset_top.clone().unwrap_or(Len::Auto),
            self.inset_right.clone().unwrap_or(Len::Auto),
            self.inset_bottom.clone().unwrap_or(Len::Auto),
        ))
    }

    /// The stated flex base size; `auto` and `fit-content` leave the item's own size.
    fn stated_flex_basis(&self) -> Option<Len> {
        match &self.flex_basis {
            Some(crate::value::SizeValue::Length(length)) => Some(length.clone()),
            _ => None,
        }
    }

    /// The transition list these longhands compose, or `None` when the style states
    /// no transition at all — then the control's own transitions stay in place.
    ///
    /// A component the style did not state takes its CSS initial value: `all`, `0s`,
    /// `ease`, `0s`. The four lists line up by index and a shorter one repeats.
    pub fn transition_list(&self) -> Option<TransitionList> {
        if self.transition_property.is_none()
            && self.transition_duration.is_none()
            && self.transition_timing_function.is_none()
            && self.transition_delay.is_none()
        {
            return None;
        }
        let components = TransitionComponents {
            properties: self.transition_property.clone().unwrap_or_default(),
            durations: self.transition_duration.clone().unwrap_or_default(),
            easings: self.transition_timing_function.clone().unwrap_or_default(),
            delays: self.transition_delay.clone().unwrap_or_default(),
        };
        Some(components.list())
    }

    /// Resolve declarations in source order, later ones winning.
    ///
    /// `parent` supplies the value for `inherit` and, on an inherited property, for
    /// `unset`; an inherited property with no declaration at all also takes the
    /// parent's value. Without a parent those resolve to the initial value.
    pub fn resolve(
        declarations: &[Declaration],
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> Self {
        Self::resolve_ordered(declarations.iter(), variables, parent)
    }

    pub(crate) fn resolve_ordered<'a>(
        declarations: impl IntoIterator<Item = &'a Declaration>,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
    ) -> Self {
        Self::resolve_authored(declarations, variables, parent, &Default::default())
    }

    pub(crate) fn resolve_authored<'a>(
        declarations: impl IntoIterator<Item = &'a Declaration>,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
        authored: &ui_core::style::AuthoredStyle,
    ) -> Self {
        Self::resolve_formatted(
            declarations,
            variables,
            parent,
            authored,
            Default::default(),
        )
    }

    pub(crate) fn resolve_formatted<'a>(
        declarations: impl IntoIterator<Item = &'a Declaration>,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
        authored: &ui_core::style::AuthoredStyle,
        formatting: ui_core::style::FormattingContext,
    ) -> Self {
        Self::resolve_applicable(
            declarations,
            variables,
            parent,
            authored,
            formatting,
            |_| true,
        )
    }

    pub(crate) fn resolve_applicable<'a>(
        declarations: impl IntoIterator<Item = &'a Declaration>,
        variables: &VariableSet,
        parent: Option<&ComputedStyle>,
        authored: &ui_core::style::AuthoredStyle,
        formatting: ui_core::style::FormattingContext,
        applies: impl Fn(&Declaration) -> bool,
    ) -> Self {
        let declarations: Vec<_> = declarations.into_iter().collect();
        let custom_properties = crate::custom::ComputedCustomProperties::resolve(
            declarations.iter().copied(),
            variables,
            parent.map(|parent| &parent.custom_properties),
        );
        let mut ordered = Vec::new();
        for declaration in declarations {
            match declaration {
                Declaration::Pending(value) => ordered.extend(
                    value
                        .resolve(&custom_properties, variables)
                        .into_iter()
                        .map(std::borrow::Cow::Owned),
                ),
                declaration => ordered.push(std::borrow::Cow::Borrowed(declaration)),
            }
        }
        let declarations: Vec<_> = ordered
            .into_iter()
            .filter(|declaration| applies(declaration))
            .collect();
        let mut style = Self::default();
        style.formatting = formatting;
        style.custom_properties = custom_properties;
        style.context = parent.map(|parent| parent.context).unwrap_or_default();
        if let Some(font) = declarations
            .iter()
            .rev()
            .find(|declaration| matches!(declaration.as_ref(), Declaration::FontSize(_)))
        {
            font.resolve_into(&mut style, variables, parent);
        }
        if let Some(size) = authored.text.size {
            style.font_size = Some(size);
            style
                .dependencies
                .set_parent(ui_core::text::TextProperty::Size, false);
        }
        if parent.is_none() {
            style.context.root_font_size = style
                .font_size
                .unwrap_or(crate::property::FONT_SIZE.initial);
        }
        for declaration in declarations {
            if matches!(declaration.as_ref(), Declaration::FontSize(_)) {
                continue;
            }
            declaration.resolve_into(&mut style, variables, parent);
        }
        style.apply_authored(authored);
        style.inherit_missing_from(parent);
        style.settle_overflow();
        style.settle_decoration(parent);
        style
    }

    /// Overflow's two axes are one computed-value pair: a declared axis makes
    /// the other definite (starting from `visible`), and CSS Overflow 3 §3.1
    /// adjusts a `visible` axis next to a scrolling or clipping one.
    fn settle_overflow(&mut self) {
        if self.overflow_x.is_none() && self.overflow_y.is_none() {
            return;
        }
        let (x, y) = crate::property::OverflowValue::pair(
            self.overflow_x
                .unwrap_or(crate::property::OverflowValue::Visible),
            self.overflow_y
                .unwrap_or(crate::property::OverflowValue::Visible),
        );
        self.overflow_x = Some(x);
        self.overflow_y = Some(y);
    }

    fn apply_authored(&mut self, authored: &ui_core::style::AuthoredStyle) {
        let text = &authored.text;
        macro_rules! overlay {
            ($target:ident, $source:ident) => {
                if let Some(value) = &text.$source {
                    self.$target = Some(value.clone());
                }
            };
        }
        overlay!(font_size, size);
        overlay!(font_weight, weight);
        overlay!(font_family, family);
        overlay!(font_variation_settings, variations);
        overlay!(font_feature_settings, features);
        overlay!(font_kerning, kerning);
        overlay!(font_variant_ligatures, font_variant_ligatures);
        overlay!(font_variant_caps, font_variant_caps);
        overlay!(font_variant_numeric, font_variant_numeric);
        overlay!(font_variant_east_asian, font_variant_east_asian);
        overlay!(font_variant_position, font_variant_position);
        overlay!(letter_spacing, letter_spacing);
        overlay!(word_spacing, word_spacing);
        overlay!(line_height, line_height);
        overlay!(text_align, align);
        overlay!(text_indent, indent);
        overlay!(line_clamp, line_limit);
        overlay!(white_space, white_space);
        overlay!(overflow_wrap, overflow_wrap);
        if let Some(italic) = text.italic {
            self.font_style = Some(if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            });
        }
        for (property, stated) in [
            (ui_core::text::TextProperty::Size, text.size.is_some()),
            (ui_core::text::TextProperty::Weight, text.weight.is_some()),
            (
                ui_core::text::TextProperty::LetterSpacing,
                text.letter_spacing.is_some(),
            ),
            (
                ui_core::text::TextProperty::WordSpacing,
                text.word_spacing.is_some(),
            ),
            (
                ui_core::text::TextProperty::LineHeight,
                text.line_height.is_some(),
            ),
            (ui_core::text::TextProperty::Indent, text.indent.is_some()),
        ] {
            if stated {
                self.relative.replace_text(property, None);
                self.dependencies.set_parent(property, false);
            }
        }
        if let Some(color) = authored.color {
            self.color = Some(color);
            self.dependencies
                .set_parent(ui_core::PaintProperty::Color, false);
        }
        self.position = self.position.or(authored.position);
    }

    /// CSS `text-decoration-line` is not inherited, but its lines propagate: a
    /// descendant adds to its ancestors' set, and `none` cannot remove them.
    pub(crate) fn settle_decoration(&mut self, parent: Option<&ComputedStyle>) {
        let inherited = parent
            .filter(|_| !self.formatting.atomic_inline)
            .filter(|_| !matches!(self.position, Some(Position::Absolute | Position::Fixed)))
            .map(|parent| parent.text_decoration_effective.clone())
            .unwrap_or_default();
        let Some(own) = self.own_decoration() else {
            self.text_decoration_effective = inherited;
            return;
        };
        let mut decorations = inherited.to_vec();
        decorations.push(own);
        self.text_decoration_effective = decorations.into();
    }

    fn own_decoration(&self) -> Option<TextDecoration> {
        let lines = self.text_decoration_line.unwrap_or_default();
        if lines.is_empty() {
            return None;
        }
        let font = TextStyle {
            size: self.font_size.unwrap_or(crate::property::FONT_SIZE.initial),
            weight: self.font_weight.unwrap_or_default(),
            italic: self.font_style == Some(FontStyle::Italic),
            family: self.font_family.unwrap_or_default(),
            variations: self.font_variation_settings.unwrap_or_default(),
            features: self.font_feature_settings.clone().unwrap_or_default(),
            ..TextStyle::default()
        };
        Some(TextDecoration {
            lines,
            style: self.text_decoration_style.unwrap_or_default(),
            font,
            color: self.color.unwrap_or(Color::BLACK),
        })
    }

    /// Write the properties this style declares into a template style sink.
    ///
    /// Values the style does not declare stay unsettled, so a sheet that only sets a
    /// fill leaves the builder's padding and curve alone.
    pub fn lower_into_sink(&self, sink: &mut ui_core::style::StyleSink) {
        self.lower_into_sink_for(StyleNeeds::ALL, sink);
    }

    /// Lower only the properties the element's groups consume.
    pub fn lower_into_sink_for(&self, needs: StyleNeeds, sink: &mut ui_core::style::StyleSink) {
        let mut relative = self.relative.clone();
        relative.retain_needs(needs);
        sink.relative_lengths((!relative.is_empty()).then(|| Box::new(relative)));
        let inherit_parent = !self.formatting.atomic_inline
            && !matches!(self.position, Some(Position::Absolute | Position::Fixed));
        if !self.text_decoration_effective.is_empty() || !inherit_parent {
            sink.decoration_propagation(ui_core::style::DecorationPropagation {
                inherit_parent,
                own: self.own_decoration(),
            });
        }
        if needs.contains(StyleNeeds::INK)
            && let Some(color) = self.color
        {
            sink.ink(color);
        }
        if needs.contains(StyleNeeds::VISIBILITY)
            && let Some(visibility) = self.visibility
        {
            sink.visible(visibility == crate::property::Visibility::Visible);
        }
        // The metrics that change measurement are also the inheritance chain: a
        // container that paints no glyphs still carries the animated size down to the
        // leaves that do, so they are lowered wherever the cascade states them.
        sink.dependencies(self.dependencies);
        if let Some(size) = self.font_size {
            sink.font_size(size);
        }
        if let Some(weight) = self.font_weight {
            sink.font_weight(weight);
        }
        if let Some(spacing) = self.letter_spacing {
            sink.letter_spacing(spacing);
        }
        if let Some(spacing) = self.word_spacing {
            sink.word_spacing(spacing);
        }
        if let Some(height) = self.line_height {
            sink.line_height(height);
        }
        if let Some(indent) = self.text_indent {
            sink.text_indent(indent);
        }
        if needs.contains(StyleNeeds::TEXT) {
            if let Some(style) = self.font_style {
                sink.font_style(style == FontStyle::Italic);
            }
            if let Some(family) = self.font_family {
                sink.font_family(family);
            }
            if let Some(variations) = self.font_variation_settings {
                sink.font_variation_settings(variations);
            }
            if let Some(features) = &self.font_feature_settings {
                sink.font_feature_settings(features.clone());
            }
            if let Some(kerning) = self.font_kerning {
                sink.font_kerning(kerning);
            }
            if let Some(ligatures) = self.font_variant_ligatures {
                sink.font_variant_ligatures(ligatures);
            }
            if let Some(caps) = self.font_variant_caps {
                sink.font_variant_caps(caps);
            }
            if let Some(numeric) = self.font_variant_numeric {
                sink.font_variant_numeric(numeric);
            }
            if let Some(east_asian) = self.font_variant_east_asian {
                sink.font_variant_east_asian(east_asian);
            }
            if let Some(position) = self.font_variant_position {
                sink.font_variant_position(position);
            }
            if let Some(align) = self.text_align {
                sink.text_align(align);
            }
            if let Some(limit) = self.line_clamp {
                sink.line_limit(limit);
            }
            if let Some(white_space) = self.white_space {
                sink.white_space(white_space);
            }
            if let Some(overflow_wrap) = self.overflow_wrap {
                sink.overflow_wrap(overflow_wrap);
            }
        }
        if needs.contains(StyleNeeds::FILL) {
            if let Some(fill) = self.background_color {
                sink.fill(fill);
            }
            if let Some(image) = self.background_image {
                sink.background_image(image.gradient());
            }
        }
        if needs.contains(StyleNeeds::RADIUS)
            && let Some(radius) = self.border_radius
        {
            sink.radius(radius);
        }
        if needs.contains(StyleNeeds::BORDER)
            && let Some(style) = self.border_style
        {
            sink.border_style(stroke_style(style));
            let border = match style {
                BorderStyle::None => None,
                BorderStyle::Solid | BorderStyle::Dashed | BorderStyle::Dotted => {
                    let width = self
                        .border_width
                        .unwrap_or(crate::property::BORDER_WIDTH.initial);
                    (width > 0.0).then(|| {
                        let colour = self
                            .border_color
                            .unwrap_or_default()
                            .resolve(self.color.unwrap_or(Color::BLACK));
                        (colour, width)
                    })
                }
            };
            sink.border(border);
            if border.is_some()
                && self.border_color.unwrap_or_default() == crate::value::ColorValue::CurrentColor
            {
                sink.border_current_color();
            }
        }
        if needs.contains(StyleNeeds::OUTLINE)
            && let Some(style) = self.outline_style
        {
            sink.outline_style(stroke_style(style));
            let outline = match style {
                BorderStyle::None => None,
                BorderStyle::Solid | BorderStyle::Dashed | BorderStyle::Dotted => {
                    let width = self
                        .outline_width
                        .unwrap_or(crate::property::OUTLINE_WIDTH.initial);
                    let colour = self
                        .outline_color
                        .unwrap_or_default()
                        .resolve(self.color.unwrap_or(Color::BLACK));
                    Some((colour, width))
                }
            };
            sink.outline(outline);
            if outline.is_some()
                && self.outline_color.unwrap_or_default() == crate::value::ColorValue::CurrentColor
            {
                sink.outline_current_color();
            }
            sink.outline_offset(self.outline_offset.unwrap_or(0.0));
        }
        if needs.contains(StyleNeeds::SHADOW)
            && let Some(shadow) = &self.box_shadow
        {
            sink.shadows(match shadow {
                BoxShadow::None => None,
                _ => Some(ui_core::render::paint::ShadowList::with_current_color(
                    shadow
                        .layers()
                        .iter()
                        .map(|layer| (shadow_spec(*layer, self.color), layer.colour.is_none())),
                )),
            });
        }
        if needs.contains(StyleNeeds::OPACITY)
            && let Some(opacity) = self.opacity
        {
            sink.opacity(opacity);
        }
        if needs.contains(StyleNeeds::TRANSFORM) {
            if let Some(transform) = &self.transform {
                sink.transform(transform.clone());
            }
            if let Some(origin) = &self.transform_origin {
                sink.transform_origin(origin.clone());
            }
        }
        if needs.contains(StyleNeeds::PADDING)
            && let Some(padding) = self.padding.clone()
        {
            sink.padding(padding);
        }
        if needs.contains(StyleNeeds::MARGIN)
            && let Some(margin) = self.margin.clone()
        {
            sink.margin(margin);
        }
        if needs.contains(StyleNeeds::GAP) {
            if let Some(gap) = self.row_gap {
                sink.row_gap(gap);
            }
            if let Some(gap) = self.column_gap {
                sink.column_gap(gap);
            }
        }
        if needs.contains(StyleNeeds::JUSTIFY_CONTENT)
            && let Some(justify) = self.justify_content
        {
            sink.justify_content(justify);
        }
        if needs.contains(StyleNeeds::ALIGN_ITEMS)
            && let Some(align) = self.align_items
        {
            let (stretch, position, baseline) = align.cross_axis();
            sink.cross_align(stretch);
            sink.cross_pos(position);
            sink.cross_baseline(baseline);
        }
        if needs.contains(StyleNeeds::SELF_ALIGN) {
            if let Some(align) = self.align_self.and_then(AlignSelf::grid_align) {
                sink.self_align(align);
            }
            if let Some(align) = self.justify_self.and_then(AlignSelf::grid_align) {
                sink.self_justify(align);
            }
        }
        if needs.contains(StyleNeeds::SIZE) {
            if let Some(sizing) = self.box_sizing {
                sink.box_sizing(sizing);
            }
            let basis = self.stated_flex_basis();
            let zero_basis = basis.as_ref().is_some_and(|length| match length {
                Len::Px(value) | Len::Pct(value) => *value == 0.0,
                Len::Auto | Len::Calc(_) => false,
            });
            if let Some(grow) = self.flex_grow {
                sink.grow_x(grow.grow(zero_basis));
                sink.grow_y(grow.grow(zero_basis));
            }
            if let Some(basis) = basis {
                sink.flex_basis(basis);
            }
            if let Some(shrink) = self.flex_shrink {
                sink.flex_shrink(shrink);
            }
        }
        if needs.contains(StyleNeeds::PLACEMENT) {
            if let Some(position) = self.position {
                sink.position(position);
            }
            if let Some(inset) = self.inset() {
                sink.inset(inset);
            }
            if let Some(z) = self.z_index {
                sink.z(z);
            }
        }
        if needs.contains(StyleNeeds::CLIP) {
            if let Some(overflow) = self.overflow_x {
                sink.overflow_x(overflow.overflow());
            }
            if let Some(overflow) = self.overflow_y {
                sink.overflow_y(overflow.overflow());
            }
        }
        if let Some(behavior) = self.scroll_behavior {
            sink.scroll_behavior(behavior.behavior());
        }
        if let Some(behavior) = self.overscroll_behavior_x {
            sink.overscroll_behavior_x(behavior);
        }
        if let Some(behavior) = self.overscroll_behavior_y {
            sink.overscroll_behavior_y(behavior);
        }
        if needs.contains(StyleNeeds::SIZE) {
            if let Some(width) = &self.width {
                sink.width(width.axis());
            }
            if let Some(height) = &self.height {
                sink.height(height.axis());
            }
            if let Some(ratio) = self.aspect_ratio {
                sink.aspect_ratio(ratio.ratio());
            }
            if let Some(value) = self.interpolate_size {
                sink.interpolate_size(value);
            }
            if let Some(min) = self.min_width.clone() {
                sink.min_width(min);
            }
            if let Some(min) = self.min_height.clone() {
                sink.min_height(min);
            }
            if let Some(max) = self.max_width.clone() {
                sink.max_width(max);
            }
            if let Some(max) = self.max_height.clone() {
                sink.max_height(max);
            }
        }
        if needs.contains(StyleNeeds::CURSOR)
            && let Some(cursor) = self.cursor
        {
            sink.cursor(cursor);
        }
        if needs.contains(StyleNeeds::POINTER_EVENTS)
            && let Some(events) = self.pointer_events
        {
            sink.pointer_events(events == PointerEvents::None);
        }
        if needs.contains(StyleNeeds::TRANSITIONS)
            && let Some(transitions) = self.transition_list()
        {
            sink.transitions(transitions.lower());
            sink.text_transitions(transitions.lower_text());
            sink.layout_transitions(transitions.lower_layout());
        }
    }

    /// Write the properties this style declares into `decl`.
    ///
    /// Values the style does not declare stay as the caller built them, so a sheet
    /// that only sets a fill leaves a control's padding and curve alone.
    pub fn lower_into(&self, decl: &mut Decl) {
        if let Some(fill) = self.background_color {
            decl.set_fill(fill);
        }
        if let Some(radius) = self.border_radius {
            decl.set_corners(radius);
        }
        if let Some(opacity) = self.opacity {
            // CSS clamps opacity; the engine composites a 0..=1 factor.
            decl.paint.opacity = Some(opacity.clamp(0.0, 1.0));
        }
        if let Some(padding) = self.padding.clone() {
            decl.box_model.padding = padding;
        }
        if let Some(margin) = self.margin.clone() {
            decl.box_model.margin = margin;
        }
        if self.row_gap == self.column_gap
            && let Some(gap) = self.row_gap
            && let Some(params) = decl.data.params_mut()
        {
            params.gap = gap;
        }
        if let Some(align) = self.align_items
            && let Some(params) = decl.data.params_mut()
        {
            let (stretch, position, baseline) = align.cross_axis();
            params.cross_align = stretch;
            params.cross_pos = position;
            params.cross_baseline = baseline;
        }
        if let Some(align) = self.align_self
            && let Some(align) = align.grid_align()
        {
            decl.grid.align = Some(align);
        }
        if let Some(align) = self.justify_self
            && let Some(align) = align.grid_align()
        {
            decl.grid.justify = Some(align);
        }
        if let Some(grow) = self.flex_grow {
            let basis = self.stated_flex_basis();
            let zero_basis = basis.is_some_and(|length| match length {
                Len::Px(value) => value == 0.0,
                Len::Pct(value) => value == 0.0,
                Len::Auto | Len::Calc(_) => false,
            });
            let grow = grow.grow(zero_basis);
            decl.size_class.grow_x = grow;
            decl.size_class.grow_y = grow;
        }
        if let Some(position) = self.position {
            decl.placement.position = position;
        }
        if let Some(z) = self.z_index {
            decl.placement.z = z;
        }
        if let Some(overflow) = self.overflow_x
            && let Some(params) = decl.data.params_mut()
        {
            params.clip.x = overflow.overflow();
        }
        if let Some(overflow) = self.overflow_y
            && let Some(params) = decl.data.params_mut()
        {
            params.clip.y = overflow.overflow();
        }
        if let Some(inset) = self.inset() {
            for (side, value) in [
                (&mut decl.placement.inset.left, inset.left),
                (&mut decl.placement.inset.top, inset.top),
                (&mut decl.placement.inset.right, inset.right),
                (&mut decl.placement.inset.bottom, inset.bottom),
            ] {
                if value != Len::Auto {
                    *side = value;
                }
            }
        }
        if let Some(cursor) = self.cursor {
            decl.cursor = Some(cursor);
        }
        if let Some(events) = self.pointer_events {
            let pass_through = Sense::PASS_THROUGH.bits();
            decl.sense = match events {
                PointerEvents::Auto => Sense::from_bits(decl.sense.bits() & !pass_through),
                PointerEvents::None => Sense::from_bits(decl.sense.bits() | pass_through),
            };
        }
        if let Some(transitions) = self.transition_list() {
            decl.transitions = transitions.lower();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
/// Context that must propagate even through elements with fixed own font sizes.
pub struct ComputedContext {
    pub root_font_size: f32,
}

impl Default for ComputedContext {
    fn default() -> Self {
        Self {
            root_font_size: crate::property::FONT_SIZE.initial,
        }
    }
}

/// An omitted shadow colour is `currentColor`; a sheet that never states `color` still
/// paints the CSS initial black.
fn shadow_spec(layer: ShadowLayer, current: Option<Color>) -> ui_core::tree::ShadowSpec {
    ui_core::tree::ShadowSpec::new(
        layer.colour.or(current).unwrap_or(Color::BLACK),
        layer.dx,
        layer.dy,
        layer.blur,
        layer.spread,
        layer.inset,
    )
}

#[cfg(test)]
mod tests {
    use ui_core::{
        Color, Corners, CursorShape, Decl, Easing, Id, LayoutProperty, NodeKind, PaintProperty,
        Sense,
        layout::{Grow, Len, LenInsets},
        text::{DecorationLines, FontVariantCaps, FontVariantLigatures, FontVariantNumeric},
    };

    use super::ComputedStyle;
    use crate::property::{BorderStyle, Declaration, FontVariantValue, PointerEvents, PropertyId};
    use crate::sheet::{DeclarationBuilder, Origin, Selector, StyleSheet};
    use crate::transition::{
        EASE, Transition, TransitionEasings, TransitionEntry, TransitionList, TransitionProperties,
        TransitionTarget, TransitionTimes,
    };
    use crate::value::{SizeValue, Value, var, var_or};
    use crate::variable::{Token, VariableSet};

    const ACCENT: Color = Color::rgb(0.2, 0.4, 0.9);

    #[test]
    fn a_style_lowers_the_declared_properties_into_a_sink() {
        let computed = ComputedStyle::resolve(
            &[
                Declaration::BackgroundColor(ACCENT.into()),
                Declaration::BorderRadius(Corners::all(6.0).into()),
                Declaration::Padding(LenInsets::all(8.0).into()),
                Declaration::Opacity(0.5.into()),
                Declaration::PointerEvents(PointerEvents::None.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink(&mut sink);

        let mut expected = ui_core::style::StyleSink::default();
        expected.fill(ACCENT);
        expected.radius(Corners::all(6.0));
        expected.padding(LenInsets::all(8.0));
        expected.opacity(0.5);
        expected.pointer_events(true);
        assert_eq!(sink, expected, "undeclared properties stay unsettled");
    }

    #[test]
    fn background_image_lowers_to_the_box_gradient_and_none_clears_it() {
        use crate::property::BackgroundImage;

        let image = BackgroundImage::linear(
            Color::WHITE,
            ACCENT,
            ui_core::render::draw::GradientAxis::Horizontal,
        );
        let computed = ComputedStyle::resolve(
            &[Declaration::BackgroundImage(image.into())],
            &VariableSet::new(),
            None,
        );
        assert_eq!(computed.background_image, Some(image));

        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.background_image(image.gradient());
        assert_eq!(sink, expected);

        let cleared = ComputedStyle::resolve(
            &[Declaration::BackgroundImage(BackgroundImage::None.into())],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        cleared.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.background_image(None);
        assert_eq!(
            sink, expected,
            "`none` is a declaration that clears the builder's gradient"
        );
    }

    #[test]
    fn a_text_leaf_ignores_a_box_property_change() {
        let computed = ComputedStyle::resolve(
            &[
                Declaration::BackgroundColor(ACCENT.into()),
                Declaration::BorderRadius(Corners::all(6.0).into()),
                Declaration::Color(ACCENT.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink_for(ui_core::style::StyleNeeds::INK, &mut sink);

        let mut expected = ui_core::style::StyleSink::default();
        expected.ink(ACCENT);
        assert_eq!(
            sink, expected,
            "a text leaf lowers ink and leaves the box properties untouched"
        );
    }

    #[test]
    fn a_zero_flex_basis_splits_the_space_and_another_basis_grows_over_it() {
        let split = ComputedStyle::resolve(
            &[
                Declaration::FlexBasis(SizeValue::Length(Len::Px(0.0)).into()),
                Declaration::FlexGrow(crate::value::GrowValue::Weight(2.0).into()),
            ],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        split.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.flex_basis(Len::Px(0.0));
        expected.grow_x(Grow::Split(2.0));
        expected.grow_y(Grow::Split(2.0));
        assert_eq!(sink, expected);

        let grow = ComputedStyle::resolve(
            &[
                Declaration::FlexBasis(SizeValue::Length(Len::Px(20.0)).into()),
                Declaration::FlexGrow(crate::value::GrowValue::Weight(1.0).into()),
            ],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        grow.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.flex_basis(Len::Px(20.0));
        expected.grow_x(Grow::Flex(1.0));
        expected.grow_y(Grow::Flex(1.0));
        assert_eq!(sink, expected);
    }

    #[test]
    fn overflow_axes_compute_as_a_pair() {
        use crate::property::OverflowValue;

        let scroll = ComputedStyle::resolve(
            &[
                Declaration::OverflowX(OverflowValue::Visible.into()),
                Declaration::OverflowY(OverflowValue::Scroll.into()),
            ],
            &VariableSet::new(),
            None,
        );
        assert_eq!(scroll.overflow_x, Some(OverflowValue::Auto));
        assert_eq!(scroll.overflow_y, Some(OverflowValue::Scroll));

        let clip = ComputedStyle::resolve(
            &[Declaration::OverflowY(OverflowValue::Clip.into())],
            &VariableSet::new(),
            None,
        );
        assert_eq!(clip.overflow_x, Some(OverflowValue::Hidden));
        assert_eq!(clip.overflow_y, Some(OverflowValue::Clip));

        let mut sink = ui_core::style::StyleSink::default();
        clip.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.overflow_x(ui_core::layout::Overflow::Hidden);
        expected.overflow_y(ui_core::layout::Overflow::Clip);
        assert_eq!(sink, expected);
    }

    #[test]
    fn overflow_shorthand_inherits_each_axis_from_its_own_parent() {
        use crate::property::OverflowValue;

        let parent = ComputedStyle::resolve(
            &[
                Declaration::OverflowX(OverflowValue::Hidden.into()),
                Declaration::OverflowY(OverflowValue::Scroll.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let child = ComputedStyle::resolve(
            &[Declaration::Overflow(Value::Inherit)],
            &VariableSet::new(),
            Some(&parent),
        );
        assert_eq!(child.overflow_x, Some(OverflowValue::Hidden));
        assert_eq!(child.overflow_y, Some(OverflowValue::Scroll));
    }

    #[test]
    fn a_later_font_variant_shorthand_resets_the_longhands() {
        let computed = ComputedStyle::resolve(
            &[
                Declaration::FontVariantCaps(FontVariantCaps::SmallCaps.into()),
                Declaration::FontVariantLigatures(FontVariantLigatures::NONE.into()),
                Declaration::FontVariant(Value::Literal(FontVariantValue {
                    caps: FontVariantCaps::PetiteCaps,
                    ..FontVariantValue::NORMAL
                })),
            ],
            &VariableSet::new(),
            None,
        );
        assert_eq!(
            computed.font_variant_caps,
            Some(FontVariantCaps::PetiteCaps)
        );
        assert_eq!(
            computed.font_variant_ligatures,
            Some(FontVariantLigatures::NORMAL),
            "the shorthand resets a longhand it does not mention"
        );
        assert_eq!(
            computed.font_variant_numeric,
            Some(FontVariantNumeric::NORMAL)
        );
    }

    #[test]
    fn a_dashed_border_lowers_its_pattern_with_the_same_width_and_colour() {
        let red = Color::from_rgba8(0xff, 0, 0, 255);
        let computed = ComputedStyle::resolve(
            &[
                Declaration::BorderWidth(3.0.into()),
                Declaration::BorderStyle(BorderStyle::Dashed.into()),
                Declaration::BorderColor(red.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.border_style(ui_core::render::draw::StrokeStyle::Dashed);
        expected.border(Some((red, 3.0)));
        assert_eq!(sink, expected);
    }

    #[test]
    fn a_shadow_without_a_colour_uses_current_color() {
        let ink = Color::from_rgba8(0x20, 0x40, 0x60, 255);
        let computed = ComputedStyle::resolve(
            &[
                Declaration::Color(ink.into()),
                Declaration::BoxShadow(
                    crate::property::BoxShadow::Shadow(crate::property::ShadowLayer::new(
                        1.0, 2.0, 0.0,
                    ))
                    .into(),
                ),
            ],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.ink(ink);
        expected.shadows(Some(
            ui_core::render::paint::ShadowList::with_current_color([(
                ui_core::tree::ShadowSpec::new(ink, 1.0, 2.0, 0.0, 0.0, false),
                true,
            )]),
        ));
        assert_eq!(sink, expected);

        let child = ComputedStyle::resolve(
            &[
                Declaration::Color(Color::WHITE.into()),
                Declaration::BoxShadow(Value::Inherit),
            ],
            &VariableSet::new(),
            Some(&computed),
        );
        let mut sink = ui_core::style::StyleSink::default();
        child.lower_into_sink(&mut sink);
        expected.ink(Color::WHITE);
        let mut dependencies = ui_core::style::StyleDependencies::NONE;
        dependencies.set_parent(ui_core::PaintProperty::Shadow, true);
        expected.dependencies(dependencies);
        expected.shadows(Some(
            ui_core::render::paint::ShadowList::with_current_color([(
                ui_core::tree::ShadowSpec::new(Color::WHITE, 1.0, 2.0, 0.0, 0.0, false),
                true,
            )]),
        ));
        assert_eq!(
            sink, expected,
            "inherit preserves currentColor so it uses the child's own colour"
        );
    }

    #[test]
    fn text_decoration_propagates_to_descendants() {
        let parent = ComputedStyle::resolve(
            &[Declaration::TextDecoration(
                DecorationLines::UNDERLINE.into(),
            )],
            &VariableSet::new(),
            None,
        );
        assert_eq!(parent.text_decoration_effective.len(), 1);
        assert_eq!(
            parent.text_decoration_effective[0].lines,
            DecorationLines::UNDERLINE
        );

        let child = ComputedStyle::resolve(
            &[Declaration::TextDecorationLine(
                DecorationLines::NONE.into(),
            )],
            &VariableSet::new(),
            Some(&parent),
        );
        let mut sink = ui_core::style::StyleSink::default();
        child.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        expected.decoration_propagation(ui_core::style::DecorationPropagation {
            inherit_parent: true,
            own: None,
        });
        assert_eq!(
            sink, expected,
            "a child's `none` cannot remove an ancestor's decoration"
        );
    }

    #[test]
    fn decoration_origins_preserve_overlapping_lines_and_stop_at_out_of_flow_children() {
        use ui_core::text::TextDecorationStyle;
        let parent = ComputedStyle::resolve(
            &[
                Declaration::TextDecorationLine(DecorationLines::UNDERLINE.into()),
                Declaration::TextDecorationStyle(TextDecorationStyle::Wavy.into()),
                Declaration::FontSize(crate::value::specified::LengthPercentage::Px(20.0).into()),
                Declaration::Color(Color::WHITE.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let child = ComputedStyle::resolve(
            &[
                Declaration::TextDecorationLine(DecorationLines::UNDERLINE.into()),
                Declaration::TextDecorationStyle(TextDecorationStyle::Double.into()),
                Declaration::FontSize(crate::value::specified::LengthPercentage::Px(10.0).into()),
                Declaration::Color(Color::BLACK.into()),
            ],
            &VariableSet::new(),
            Some(&parent),
        );
        assert_eq!(child.text_decoration_effective.len(), 2);
        assert_eq!(
            child.text_decoration_effective[0],
            parent.text_decoration_effective[0]
        );
        assert_eq!(child.text_decoration_effective[0].font.size, 20.0);
        assert_eq!(child.text_decoration_effective[1].font.size, 10.0);
        assert_eq!(
            child.text_decoration_effective[1].style,
            TextDecorationStyle::Double
        );
        assert_eq!(child.text_decoration_effective[1].color, Color::BLACK);
        let grandchild = ComputedStyle::resolve(
            &[
                Declaration::TextDecorationLine(DecorationLines::NONE.into()),
                Declaration::TextDecorationStyle(TextDecorationStyle::Dotted.into()),
            ],
            &VariableSet::new(),
            Some(&child),
        );
        assert!(std::sync::Arc::ptr_eq(
            &grandchild.text_decoration_effective,
            &child.text_decoration_effective
        ));
        let absolute = ComputedStyle::resolve(
            &[Declaration::Position(
                ui_core::layout::Position::Absolute.into(),
            )],
            &VariableSet::new(),
            Some(&child),
        );
        assert!(absolute.text_decoration_effective.is_empty());
        let atomic = ComputedStyle::resolve_formatted(
            [],
            &VariableSet::new(),
            Some(&child),
            &Default::default(),
            ui_core::style::FormattingContext {
                atomic_inline: true,
            },
        );
        assert!(atomic.text_decoration_effective.is_empty());
        assert_eq!(atomic.font_size, child.font_size);
        assert_eq!(atomic.color, child.color);
        let mut sink = ui_core::style::StyleSink::default();
        atomic.lower_into_sink(&mut sink);
        let mut expected = ui_core::style::StyleSink::default();
        let mut ordinary = atomic.clone();
        ordinary.formatting.atomic_inline = false;
        ordinary.lower_into_sink(&mut expected);
        expected.decoration_propagation(ui_core::style::DecorationPropagation {
            inherit_parent: false,
            own: None,
        });
        assert_eq!(sink, expected);
        let own = ComputedStyle::resolve_formatted(
            [Declaration::TextDecorationLine(
                DecorationLines::LINE_THROUGH.into(),
            )]
            .iter(),
            &VariableSet::new(),
            Some(&child),
            &Default::default(),
            ui_core::style::FormattingContext {
                atomic_inline: true,
            },
        );
        assert_eq!(own.text_decoration_effective.len(), 1);
        assert_eq!(
            own.text_decoration_effective[0].lines,
            DecorationLines::LINE_THROUGH
        );
        let inside = ComputedStyle::resolve(&[], &VariableSet::new(), Some(&own));
        assert!(!inside.formatting.atomic_inline);
        assert!(std::sync::Arc::ptr_eq(
            &inside.text_decoration_effective,
            &own.text_decoration_effective
        ));
    }

    /// A colour or width alone leaves the builder's border alone: CSS needs a style
    /// before anything is drawn, and an inline builder border outranks the sheet.
    #[test]
    fn a_border_longhand_without_a_style_lowers_nothing() {
        let computed = ComputedStyle::resolve(
            &[Declaration::BorderWidth(2.0.into())],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink(&mut sink);
        assert_eq!(sink, ui_core::style::StyleSink::default());
    }

    #[test]
    fn a_static_style_lowers_to_the_expected_decl() {
        let sheet = StyleSheet::builder(Origin::App)
            .rule(
                Selector::class("card"),
                |declarations: DeclarationBuilder| {
                    declarations
                        .background_color(ACCENT)
                        .border_radius(Corners::all(6.0))
                        .opacity(0.5)
                        .padding(LenInsets::all(8.0))
                        .margin(LenInsets::all(4.0))
                        .cursor(CursorShape::PointingHand)
                        .pointer_events(PointerEvents::None)
                },
            )
            .build();
        let computed = computed_from(&sheet);
        let mut decl = Decl::container(Id::str("card"), NodeKind::Row);
        computed.lower_into(&mut decl);

        let paint = decl.declared_paint();
        assert_eq!(paint.fill, ACCENT);
        assert_eq!(paint.radius, Corners::all(6.0));
        assert_eq!(paint.opacity, 0.5);
        assert_eq!(decl.box_model.padding, LenInsets::all(8.0));
        assert_eq!(decl.box_model.margin, LenInsets::all(4.0));
        assert_eq!(decl.cursor, Some(CursorShape::PointingHand));
        assert!(decl.sense.contains(Sense::PASS_THROUGH));
    }

    #[test]
    fn two_properties_transition_independently() {
        let mut transitions = TransitionList::new();
        transitions.push(TransitionTarget::All, Transition::new(1.0, Easing::Linear));
        transitions.push(
            PropertyId::BackgroundColor,
            Transition::new(0.1, Easing::Linear),
        );
        transitions.push(
            PropertyId::BorderRadius,
            Transition::new(0.3, Easing::EaseIn).delayed(0.05),
        );
        let computed = ComputedStyle::resolve(
            &[Declaration::Transition(transitions)],
            &VariableSet::new(),
            None,
        );
        let mut decl = Decl::container(Id::str("card"), NodeKind::Row);
        computed.lower_into(&mut decl);

        let fill = decl
            .transitions
            .get(PaintProperty::Fill)
            .expect("background-color entry");
        assert_eq!(
            (fill.duration, fill.easing, fill.delay),
            (0.1, Easing::Linear, 0.0)
        );
        let radius = decl
            .transitions
            .get(PaintProperty::Radius)
            .expect("border-radius entry");
        assert_eq!(
            (radius.duration, radius.easing, radius.delay),
            (0.3, Easing::EaseIn, 0.05)
        );
        let opacity = decl
            .transitions
            .get(PaintProperty::Opacity)
            .expect("all entry");
        assert_eq!((opacity.duration, opacity.easing), (1.0, Easing::Linear));
        assert!(decl.transitions.get(PaintProperty::Scale).is_none());
    }

    fn computed_from(sheet: &crate::sheet::StyleSheet) -> ComputedStyle {
        let crate::SheetRule::Style(rule) = &sheet.rules[0] else {
            panic!("style rule");
        };
        ComputedStyle::resolve(&rule.declarations, &VariableSet::new(), None)
    }

    #[test]
    fn font_relative_sources_survive_resolution_and_later_declarations_clear_them() {
        use ui_core::layout::Len;
        use ui_core::render::paint::PaintProperty;
        use ui_core::render::transform::TransformOperation;
        use ui_core::style::BoxSide;
        use ui_core::text::TextProperty;

        let sheet = StyleSheet::parse(
            ".card { font-size: 2em; width: 3em; padding: 1em 2px; \
             transform: translate(1em, 2rem); transform-origin: 3em 4rem; \
             outline-width: 1em; outline-offset: 2rem; \
             border-radius: 1em 2rem 3em 4rem; \
             box-shadow: 1em 2rem 3em 1px; gap: 1em 3rem; line-height: 150%; }",
            Origin::App,
        )
        .expect("font-relative lengths are in the subset");
        let computed = computed_from(&sheet);
        assert_eq!(
            computed
                .relative
                .text(TextProperty::Size)
                .expect("font-size keeps its source")
                .resolve_value(20.0, 10.0),
            40.0
        );
        assert_eq!(
            computed
                .relative
                .layout(LayoutProperty::Width)
                .expect("width keeps its source")
                .resolve_value(20.0, 10.0),
            60.0
        );
        assert!(
            computed.relative.padding(BoxSide::Top).is_some(),
            "the vertical shorthand edge stays relative"
        );
        assert!(
            computed.relative.padding(BoxSide::Left).is_none(),
            "the pixel shorthand edge has no source"
        );
        let transform = computed
            .relative
            .transform()
            .expect("transform keeps its source")
            .resolve(20.0, 10.0);
        assert_eq!(
            transform.operations(),
            [TransformOperation::Translate {
                x: Len::Px(20.0),
                y: Len::Px(20.0),
            }]
        );
        let origin = computed
            .relative
            .transform_origin()
            .expect("transform-origin keeps its source")
            .resolve(20.0, 10.0);
        assert_eq!((origin.x, origin.y), (Len::Px(60.0), Len::Px(40.0)));
        assert_eq!(
            computed
                .relative
                .paint(PaintProperty::OutlineWidth)
                .expect("outline width keeps its source")
                .resolve_value(20.0, 10.0),
            20.0
        );
        assert_eq!(
            computed
                .relative
                .paint(PaintProperty::OutlineOffset)
                .expect("outline offset keeps its source")
                .resolve_value(20.0, 10.0),
            20.0
        );
        let radius = computed
            .relative
            .radius()
            .expect("border-radius keeps its sources")
            .resolve(20.0, 10.0, Corners::ZERO);
        assert_eq!(
            (radius.tl, radius.tr, radius.br, radius.bl),
            (20.0, 20.0, 60.0, 40.0)
        );
        let target = ui_core::render::paint::ShadowList::new([ui_core::tree::ShadowSpec::new(
            ui_core::Color::BLACK,
            20.0,
            20.0,
            60.0,
            1.0,
            false,
        )]);
        let shadow = computed
            .relative
            .shadows()
            .expect("box-shadow keeps its axes")
            .resolve(20.0, 10.0, &target)
            .as_slice()[0];
        assert_eq!(
            (shadow.dx, shadow.dy, shadow.blur, shadow.spread),
            (20.0, 20.0, 60.0, 1.0)
        );
        assert_eq!(
            computed
                .relative
                .layout(LayoutProperty::RowGap)
                .expect("row gap keeps its source")
                .resolve_value(20.0, 10.0),
            20.0
        );
        assert_eq!(
            computed
                .relative
                .layout(LayoutProperty::ColumnGap)
                .expect("column gap keeps its source")
                .resolve_value(20.0, 10.0),
            30.0
        );
        assert_eq!(
            computed
                .relative
                .text(TextProperty::LineHeight)
                .expect("line-height keeps its source")
                .resolve_value(20.0, 10.0),
            30.0
        );

        let overridden = computed_from(
            &StyleSheet::parse(
                ".card { font-size: 2em; width: 3em; width: 10px; \
                 transform: translate(1em, 2rem); transform: translate(1px, 2px); \
                 outline-width: 1em; outline-width: 2px; \
                 border-radius: 1em; border-radius: 2px; \
                 box-shadow: 1em 2px; box-shadow: 1px 2px; \
                 gap: 1em; gap: 2px; line-height: 150%; line-height: 24px; }",
                Origin::App,
            )
            .expect("the later declaration wins"),
        );
        assert!(
            overridden.relative.text(TextProperty::Size).is_some(),
            "the unrelated font-size source remains"
        );
        assert!(
            overridden.relative.layout(LayoutProperty::Width).is_none(),
            "a later absolute declaration clears the relative source"
        );
        assert!(
            overridden.relative.transform().is_none(),
            "a later absolute transform clears every relative operation"
        );
        assert!(
            overridden
                .relative
                .paint(PaintProperty::OutlineWidth)
                .is_none(),
            "a later absolute outline width clears the paint source"
        );
        assert!(
            overridden.relative.radius().is_none(),
            "a later absolute radius clears the corner sources"
        );
        assert!(
            overridden.relative.shadows().is_none(),
            "a later absolute shadow clears every layer source"
        );
        assert!(
            overridden.relative.layout(LayoutProperty::RowGap).is_none()
                && overridden
                    .relative
                    .layout(LayoutProperty::ColumnGap)
                    .is_none(),
            "a later absolute gap clears both axes"
        );
        assert!(
            overridden.relative.text(TextProperty::LineHeight).is_none(),
            "a later absolute line-height clears the text source"
        );
    }

    /// The longhands line up by index and a shorter list repeats; an entry keeps the
    /// clock its own index names, not the one before it.
    #[test]
    fn transition_longhands_compose_by_index_and_repeat() {
        let sheet = StyleSheet::parse(
            r#"
                .card {
                    transition-property: background-color, opacity;
                    transition-duration: 100ms;
                    transition-timing-function: linear;
                    transition-delay: 50ms;
                }
            "#,
            Origin::App,
        )
        .expect("the longhands are in the subset");
        let computed = computed_from(&sheet);
        let list = computed
            .transition_list()
            .expect("the longhands state a list");

        assert_eq!(
            list.entries(),
            &[
                TransitionEntry {
                    target: TransitionTarget::Property(PropertyId::BackgroundColor),
                    transition: Transition::new(0.1, Easing::Linear).delayed(0.05),
                },
                TransitionEntry {
                    target: TransitionTarget::Property(PropertyId::Opacity),
                    transition: Transition::new(0.1, Easing::Linear).delayed(0.05),
                },
            ][..],
            "the shorter duration and delay lists repeat"
        );

        let mut decl = Decl::container(Id::str("card"), NodeKind::Row);
        computed.lower_into(&mut decl);
        let fill = decl
            .transitions
            .get(PaintProperty::Fill)
            .expect("background-color travels");
        assert_eq!(
            (fill.duration, fill.easing, fill.delay),
            (0.1, Easing::Linear, 0.05)
        );
    }

    /// A duration alone is not "no transitions": CSS's initial property is `all`.
    #[test]
    fn a_duration_alone_uses_the_initial_property_and_curve() {
        let sheet = StyleSheet::parse(".card { transition-duration: 200ms; }", Origin::App)
            .expect("a duration is in the subset");
        let list = computed_from(&sheet)
            .transition_list()
            .expect("a declared duration states a list");

        assert_eq!(
            list.entries(),
            &[TransitionEntry {
                target: TransitionTarget::All,
                transition: Transition::new(0.2, EASE),
            }][..]
        );
    }

    /// The shorthand states all four longhands, so a later longhand replaces only its
    /// own component; the curve and delay from the shorthand survive.
    #[test]
    fn a_longhand_after_the_shorthand_overrides_only_its_component() {
        let sheet = StyleSheet::parse(
            r#"
                .card {
                    transition: background-color 100ms linear;
                    transition-duration: 300ms;
                }
            "#,
            Origin::App,
        )
        .expect("the shorthand and a longhand are in the subset");
        let list = computed_from(&sheet)
            .transition_list()
            .expect("the block states a list");

        assert_eq!(
            list.entries(),
            &[TransitionEntry {
                target: TransitionTarget::Property(PropertyId::BackgroundColor),
                transition: Transition::new(0.3, Easing::Linear),
            }][..]
        );
    }

    /// `TransitionComponents` is the public shape a builder composes without text.
    #[test]
    fn components_compose_the_same_list_the_text_does() {
        let mut properties = TransitionProperties::none();
        properties.push(TransitionTarget::All);
        let mut durations = TransitionTimes::default();
        durations.push(0.25);
        let mut easings = TransitionEasings::default();
        easings.push(Easing::EaseIn);
        let components = crate::transition::TransitionComponents {
            properties,
            durations,
            easings,
            delays: TransitionTimes::default(),
        };

        assert_eq!(
            components.list().entries(),
            &[TransitionEntry {
                target: TransitionTarget::All,
                transition: Transition::new(0.25, Easing::EaseIn),
            }][..]
        );
    }

    #[test]
    fn a_variable_resolves_by_its_typed_kind() {
        let variables = VariableSet::new()
            .with("--accent", Token::Colour(ACCENT))
            .with("--fast", Token::Number(0.25))
            .with("--corner", Token::Length(4.0));
        let declarations = [
            Declaration::BackgroundColor(var("--accent")),
            Declaration::Opacity(var("--fast")),
            Declaration::BorderRadius(var("--corner")),
            // A colour cannot feed padding; it falls to the initial value.
            Declaration::Padding(var("--accent")),
            Declaration::Cursor(var_or("--missing", CursorShape::PointingHand)),
        ];
        let computed = ComputedStyle::resolve(&declarations, &variables, None);

        assert_eq!(computed.background_color, Some(ACCENT));
        assert_eq!(computed.opacity, Some(0.25));
        assert_eq!(computed.border_radius, Some(Corners::all(4.0)));
        assert_eq!(computed.padding, Some(LenInsets::ZERO));
        assert_eq!(computed.cursor, Some(CursorShape::PointingHand));
    }

    #[test]
    fn an_inherited_property_reaches_a_child_and_a_box_property_does_not() {
        let parent = ComputedStyle::resolve(
            &[
                Declaration::BackgroundColor(ACCENT.into()),
                Declaration::Cursor(CursorShape::PointingHand.into()),
                Declaration::FontVariantCaps(FontVariantCaps::SmallCaps.into()),
            ],
            &VariableSet::new(),
            None,
        );
        let child = ComputedStyle::resolve(
            &[
                Declaration::BackgroundColor(Value::Unset),
                Declaration::Cursor(Value::Unset),
            ],
            &VariableSet::new(),
            Some(&parent),
        );

        assert_eq!(child.cursor, Some(CursorShape::PointingHand));
        assert_eq!(child.background_color, Some(Color::TRANSPARENT));
        assert_eq!(child.font_variant_caps, Some(FontVariantCaps::SmallCaps));

        // An inherited property with no declaration also takes the parent's value,
        // while a box property stays undeclared for the control to own.
        let bare = ComputedStyle::resolve(&[], &VariableSet::new(), Some(&parent));
        assert_eq!(bare.cursor, Some(CursorShape::PointingHand));
        assert_eq!(bare.background_color, None);

        let reset = ComputedStyle::resolve(
            &[Declaration::FontVariantCaps(FontVariantCaps::Normal.into())],
            &VariableSet::new(),
            Some(&parent),
        );
        assert_eq!(
            reset.font_variant_caps,
            Some(FontVariantCaps::Normal),
            "`normal` replaces the inherited value, so no switch is carried down"
        );
    }

    #[test]
    fn visibility_inherits_and_a_child_can_become_visible_again() {
        use crate::property::Visibility;

        let parent = ComputedStyle::resolve(
            &[Declaration::Visibility(Visibility::Hidden.into())],
            &VariableSet::new(),
            None,
        );
        let inherited = ComputedStyle::resolve(&[], &VariableSet::new(), Some(&parent));
        assert_eq!(inherited.visibility, Some(Visibility::Hidden));

        let shown = ComputedStyle::resolve(
            &[Declaration::Visibility(Visibility::Visible.into())],
            &VariableSet::new(),
            Some(&parent),
        );
        assert_eq!(
            shown.visibility,
            Some(Visibility::Visible),
            "a descendant may override the inherited value without moving layout"
        );
    }

    #[test]
    fn a_text_metric_the_element_does_not_state_is_marked_inherited() {
        let parent = ComputedStyle::resolve(
            &[Declaration::FontSize(20.0.into())],
            &VariableSet::new(),
            None,
        );
        let bare = ComputedStyle::resolve(&[], &VariableSet::new(), Some(&parent));
        assert_eq!(bare.font_size, Some(20.0));
        assert!(
            bare.dependencies
                .inherits(ui_core::text::TextProperty::Size)
        );

        let own = ComputedStyle::resolve(
            &[Declaration::FontSize(20.0.into())],
            &VariableSet::new(),
            Some(&parent),
        );
        assert_eq!(own.font_size, Some(20.0));
        assert_ne!(
            bare, own,
            "equal values do not erase different dependencies"
        );
        assert!(
            !own.dependencies.inherits(ui_core::text::TextProperty::Size),
            "a local declaration breaks the parent dependency"
        );

        let keyword = ComputedStyle::resolve(
            &[Declaration::FontSize(Value::Inherit)],
            &VariableSet::new(),
            Some(&parent),
        );
        assert_eq!(keyword.font_size, Some(20.0));
        assert!(
            keyword
                .dependencies
                .inherits(ui_core::text::TextProperty::Size),
            "an explicit inherit still follows the parent"
        );
    }

    #[test]
    fn a_text_metric_transition_takes_its_own_channel() {
        let sheet = StyleSheet::parse(
            r#"
                .card {
                    transition:
                        font-size 300ms linear,
                        letter-spacing 300ms linear,
                        word-spacing 300ms linear,
                        border-radius 100ms linear;
                }
            "#,
            Origin::App,
        )
        .expect("the transition subset covers text metrics");
        let list = computed_from(&sheet)
            .transition_list()
            .expect("the shorthand states a list");

        let text = list.lower_text();
        assert!(text.get(ui_core::text::TextProperty::Size).is_some());
        assert!(
            text.get(ui_core::text::TextProperty::LetterSpacing)
                .is_some()
        );
        assert!(text.get(ui_core::text::TextProperty::WordSpacing).is_some());
        assert!(
            text.get(ui_core::text::TextProperty::Weight).is_none(),
            "a metric the list does not name applies at once"
        );
        assert!(
            list.lower().get(PaintProperty::Radius).is_some(),
            "the paint channel keeps its own properties"
        );
        assert!(
            list.lower().get(PaintProperty::Fill).is_none(),
            "a text metric is not a paint property"
        );
    }

    #[test]
    fn a_layout_transition_takes_its_own_channel() {
        let sheet = StyleSheet::parse(
            r#"
                .card {
                    transition:
                        width 300ms linear,
                        row-gap 200ms linear,
                        top 100ms linear,
                        border-width 150ms linear,
                        border-color 120ms linear,
                        flex-shrink 250ms linear;
                }
            "#,
            Origin::App,
        )
        .expect("the transition subset covers layout properties");
        let list = computed_from(&sheet)
            .transition_list()
            .expect("the shorthand states a list");

        let layout = list.lower_layout();
        assert_eq!(
            layout
                .get(LayoutProperty::Width)
                .expect("width travels")
                .duration,
            0.3
        );
        assert_eq!(
            layout
                .get(LayoutProperty::RowGap)
                .expect("row-gap travels")
                .duration,
            0.2
        );
        assert_eq!(
            layout
                .get(LayoutProperty::Top)
                .expect("top travels")
                .duration,
            0.1
        );
        assert_eq!(
            layout
                .get(LayoutProperty::BorderWidth)
                .expect("border width reserves space")
                .duration,
            0.15
        );
        assert_eq!(
            layout
                .get(LayoutProperty::FlexShrink)
                .expect("flex-shrink travels")
                .duration,
            0.25
        );
        assert!(
            layout.get(LayoutProperty::ColumnGap).is_none(),
            "a longhand the list does not name applies at once"
        );
        assert_eq!(
            list.lower()
                .get(PaintProperty::BorderWidth)
                .expect("border width also paints the stroke")
                .duration,
            0.15
        );
        assert_eq!(
            list.lower()
                .get(PaintProperty::BorderColor)
                .expect("border colour paints the stroke")
                .duration,
            0.12
        );
        assert!(
            list.lower().get(PaintProperty::Opacity).is_none(),
            "a layout property is not a paint property"
        );
    }

    #[test]
    fn transition_shorthands_reach_each_animatable_longhand() {
        let sheet = StyleSheet::parse(
            r#"
                .card {
                    transition:
                        border 250ms,
                        outline 350ms,
                        gap 200ms,
                        inset 300ms linear,
                        flex 400ms,
                        opacity 50ms;
                }
            "#,
            Origin::App,
        )
        .expect("border, outline, gap, inset and flex are transition shorthands");
        let list = computed_from(&sheet)
            .transition_list()
            .expect("the shorthand states a list");
        let layout = list.lower_layout();

        assert_eq!(
            layout
                .get(LayoutProperty::BorderWidth)
                .expect("border expands to width")
                .duration,
            0.25
        );
        assert_eq!(
            list.lower()
                .get(PaintProperty::BorderColor)
                .expect("border expands to colour")
                .duration,
            0.25
        );
        assert_eq!(
            list.lower()
                .get(PaintProperty::OutlineWidth)
                .expect("outline expands to width")
                .duration,
            0.35
        );
        assert_eq!(
            list.lower()
                .get(PaintProperty::OutlineColor)
                .expect("outline expands to colour")
                .duration,
            0.35
        );
        for property in [LayoutProperty::RowGap, LayoutProperty::ColumnGap] {
            assert_eq!(
                layout.get(property).expect("gap expands").duration,
                0.2,
                "one gap target feeds both axes"
            );
        }
        for property in [
            LayoutProperty::Top,
            LayoutProperty::Right,
            LayoutProperty::Bottom,
            LayoutProperty::Left,
        ] {
            assert_eq!(layout.get(property).expect("inset expands").duration, 0.3);
        }
        for property in [
            LayoutProperty::FlexGrow,
            LayoutProperty::FlexShrink,
            LayoutProperty::FlexBasis,
        ] {
            assert_eq!(layout.get(property).expect("flex expands").duration, 0.4);
        }
        assert_eq!(
            list.lower()
                .get(PaintProperty::Opacity)
                .expect("the next entry keeps its own index")
                .duration,
            0.05
        );
    }

    #[test]
    fn a_text_metric_reaches_a_container_that_paints_no_glyphs() {
        let computed = ComputedStyle::resolve(
            &[Declaration::FontSize(20.0.into())],
            &VariableSet::new(),
            None,
        );
        let mut sink = ui_core::style::StyleSink::default();
        computed.lower_into_sink_for(
            ui_core::style::StyleNeeds::ALL.without(ui_core::style::StyleNeeds::TEXT),
            &mut sink,
        );
        assert_eq!(
            sink.text_style().size,
            Some(20.0),
            "the size is the inheritance chain a wrapper has to carry"
        );
    }
}
