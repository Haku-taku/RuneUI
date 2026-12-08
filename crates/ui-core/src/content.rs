//! The open content protocol and the measurement context layout hands it.
//!
//! A content implementation says how a leaf measures and, once the paint pass is
//! migrated, how it draws. The engine never matches a content kind; text, glyph
//! lists, images and application content all implement this trait.

use std::any::{Any, TypeId};
use std::rc::Rc;
use std::sync::Arc;

use crate::foundation::geom::{Color, Insets, Point, Rect, Size};
use crate::foundation::id::{Id, NodeId};
use crate::input::hit::HitBehavior;
use crate::input::sense::Sense;
use crate::layout::{AxisSize, BoxModel, Constraints, MeasureResult, SizeClass, Sizing};
use crate::render::draw::{DrawList, MathPrim, TextPrim};
use crate::text::{InlineLayout, LineLimit, StatedTextStyle, TextBlock, WhiteSpace};

mod editable;
pub(crate) use editable::Editable;

/// The presentation part used for an editable leaf's hint text.
pub const PLACEHOLDER: Id = Id::str("placeholder");

/// A content-owned presentation part and the properties it consumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StylePart {
    pub id: Id,
    pub needs: crate::style::StyleNeeds,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContentStyle {
    pub text: crate::style::TextStyleValues,
    pub ink: Option<Color>,
    pub opacity: Option<f32>,
    pub dependencies: crate::style::StyleDependencies,
    pub relative: Option<Box<crate::style::RelativeLengths>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartStyle {
    pub id: Id,
    pub style: ContentStyle,
}

/// One delivery of the element's own style and its requested presentation parts.
pub struct ContentStyles<'a> {
    pub own: ContentStyle,
    pub parts: &'a [PartStyle],
}

impl ContentStyles<'_> {
    pub fn part(&self, id: Id) -> Option<&ContentStyle> {
        self.parts
            .iter()
            .find(|part| part.id == id)
            .map(|part| &part.style)
    }
}

/// What a content implementation measured.
///
/// Every size here includes the element's padding: the content measures into the box it
/// will occupy, and the engine applies the declared bounds on top.
#[derive(Clone, Debug, Default)]
pub struct Measured {
    /// The size this content demands.
    pub content: Size,
    /// Narrowest size the content allows.
    pub min: Size,
    /// Size the content wants when unconstrained.
    pub max: Size,
    /// First baseline from the content box's top edge; zero when there is none.
    pub baseline: f32,
}

/// How the measured text wants its wrap width reported.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WrapWidth {
    /// The width the shape was given.
    Exact(f32),
    /// The box's final width minus its horizontal padding; a nowrap line uses this.
    UsedMinusPadding,
}

/// What `Content::measure` may ask the layout engine and the text service.
pub struct MeasureCtx<'a> {
    /// The space the parent offers.
    pub available: Size,
    pub box_model: BoxModel,
    /// The size class after the content's own line-box adjustment.
    pub size_class: SizeClass,
    pub decl_min: Size,
    pub decl_max: Size,
    pub host: &'a mut dyn MeasureHost,
}

/// The layout engine as content measurement sees it.
///
/// A host is scoped to the element whose content is being measured, so `find_child`
/// resolves only that element's own children.
pub trait MeasureHost {
    /// Shape and wrap `block` at `wrap`.
    fn shape(&mut self, block: &TextBlock, wrap: f32) -> Arc<InlineLayout>;

    /// The block's min-content and max-content sizes.
    fn intrinsic(&mut self, block: &TextBlock) -> (Size, Size);

    /// The child of the element being measured that declares `id`, when one exists.
    fn find_child(&self, id: Id) -> Option<NodeId>;

    /// Measure a child element under `constraints`.
    fn measure_child(&mut self, child: NodeId, constraints: Constraints) -> MeasureResult;
}

/// What insertion and placement read from a content leaf.
pub struct PlaceCtx<'a> {
    pub rect: Rect,
    /// Padding plus border resolved by the layout pass.
    pub inset: Insets,
    pub wrap_width: f32,
    pub inline: Option<&'a InlineLayout>,
    /// Resolve an inline holder's declared id to the child element it names.
    pub find_child: &'a dyn Fn(Id) -> Option<NodeId>,
}

/// What a content implementation may draw into.
///
/// The engine has already emitted the element's own shapes, clip and layers; this context
/// is what the content adds on top, in the element's own space.
pub struct PaintCtx<'a> {
    pub decorations: Arc<[crate::text::TextDecoration]>,
    pub color: Option<Color>,
    /// The frame's list; primitives append in paint order.
    pub list: &'a mut DrawList,
    /// The element these primitives belong to.
    pub owner: NodeId,
    /// The element's border box as drawn, paint-time displacement included.
    pub rect: Rect,
    /// Padding between that box and the content box.
    pub padding: Insets,
    /// The engine's blink phase for this element: `Some(false)` is the dark half, and
    /// `Some(true)` or `None` leaves a declared caret visible.
    pub blink: Option<bool>,
}

/// The width a content's lines stand in, once the engine knows the box they took.
pub fn resolve_wrap_width(width: Option<WrapWidth>, used: f32, padding: Insets) -> f32 {
    match width {
        Some(WrapWidth::Exact(width)) => width,
        Some(WrapWidth::UsedMinusPadding) => (used - padding.left - padding.right).max(0.0),
        None => f32::INFINITY,
    }
}

/// Emit one paragraph's primitives, positioned in the content box.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_text(
    ctx: &mut PaintCtx<'_>,
    block: &Arc<TextBlock>,
    ink: Color,
    lines: Option<Arc<InlineLayout>>,
    wrap_width: f32,
    caret: Option<crate::render::draw::Caret>,
    selection: Option<crate::render::selection::SelectionPrim>,
    composing: Option<std::ops::Range<usize>>,
) -> u32 {
    let pad = ctx.padding;
    ctx.list.push_text(
        ctx.owner,
        TextPrim {
            decorations: ctx.decorations.clone(),
            block: block.clone(),
            origin: Point::new(ctx.rect.origin.x + pad.left, ctx.rect.origin.y + pad.top),
            max_width: wrap_width,
            layout: lines,
            height: (ctx.rect.size.h - pad.top - pad.bottom).max(0.0),
            ink,
            caret,
            selection,
            composing,
            zoom: None,
            shape_scale: 1.0,
        },
    )
}

/// Emit one formula, positioned in the content box.
pub(crate) fn push_math(
    ctx: &mut PaintCtx<'_>,
    formula: &Arc<crate::text::formula::Formula>,
    family: &Arc<str>,
    ink: Color,
) {
    let pad = ctx.padding;
    ctx.list.push_math(
        ctx.owner,
        MathPrim {
            formula: formula.clone(),
            family: family.clone(),
            origin: Point::new(ctx.rect.origin.x + pad.left, ctx.rect.origin.y + pad.top),
            ink,
            zoom: None,
            shape_scale: 1.0,
        },
    );
}

/// Independent downstream effects of applying content state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentChanges(u8);

impl ContentChanges {
    pub const LAYOUT: Self = Self(1);
    pub const PAINT: Self = Self(2);
    pub const INTERACTION: Self = Self(4);
    pub const fn empty() -> Self {
        Self(0)
    }
    pub const fn all() -> Self {
        Self(7)
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub fn needs_layout(self) -> bool {
        self.0 & Self::LAYOUT.0 != 0
    }
    pub fn needs_paint(self) -> bool {
        self.0 & Self::PAINT.0 != 0
    }
    pub fn needs_interaction(self) -> bool {
        self.0 & Self::INTERACTION.0 != 0
    }
}

impl std::ops::BitOr for ContentChanges {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOrAssign for ContentChanges {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// The open implementation of what an element's content is.
///
/// Containers have no content. A leaf such as a paragraph, a glyph list or an
/// image implements this trait; so does application content. The engine does
/// not keep a content enum and never branches on a content type.
pub trait Content: Any + Sized {
    /// Request presentation styles without adding author elements to the tree.
    fn style_parts(&self) -> &[StylePart] {
        &[]
    }

    /// The controlled state mask and the subset currently presented by this content.
    fn presentation_states(
        &self,
        _state: &Self::State,
    ) -> (crate::view::ControlState, crate::view::ControlState) {
        (
            crate::view::ControlState::NONE,
            crate::view::ControlState::NONE,
        )
    }
    /// Mutable data belonging to one mounted instance, never to its description.
    type State: 'static;

    /// Create a fresh instance without copying another instance's caches.
    fn create_state(&self) -> Self::State;
    /// Optional node editing service, independent of the content's concrete type.
    fn editor(&self, _state: &Self::State) -> Option<crate::input::edit::Editor> {
        None
    }
    fn editor_geometry(
        &self,
        _state: &Self::State,
        _rect: Rect,
        _inset: Insets,
    ) -> Option<crate::text::TextGeometry> {
        None
    }
    /// Synchronize model changes before style and measurement.
    fn sync_state(&self, _state: &mut Self::State) -> ContentChanges {
        ContentChanges::empty()
    }
    /// Apply every declaration field and report its downstream effects.
    fn update_state(&self, previous: &Self, state: &mut Self::State) -> ContentChanges;
    /// Measure the description into this instance's state.
    fn measure(&self, state: &mut Self::State, ctx: &mut MeasureCtx<'_>) -> Measured;
    /// Paint using this instance's resolved state.
    fn paint(&self, state: &Self::State, ctx: &mut PaintCtx<'_>);

    fn inline_layout<'state>(
        &self,
        _state: &'state Self::State,
    ) -> Option<&'state Arc<InlineLayout>> {
        None
    }

    fn wrap_width(&self, _state: &Self::State) -> Option<WrapWidth> {
        None
    }

    fn hit_test(&self, _state: &Self::State, _rect: Rect, _point: Point) -> bool {
        true
    }

    fn size_class(&self, _state: &Self::State, size_class: SizeClass) -> SizeClass {
        size_class
    }

    fn hit_behavior(&self, _state: &Self::State, _sense: Sense) -> HitBehavior {
        HitBehavior::Opaque
    }

    fn has_inline_holder(&self, _state: &Self::State, _child: Id) -> bool {
        false
    }

    fn place_holders(&self, _state: &Self::State, _ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
        Vec::new()
    }

    fn apply_style(&self, _state: &mut Self::State, _styles: &ContentStyles<'_>) -> ContentChanges {
        ContentChanges::empty()
    }
}

#[doc(hidden)]
pub trait RuntimeContent: Any {
    fn style_parts(&self) -> &[StylePart] {
        &[]
    }
    fn presentation_states(&self) -> (crate::view::ControlState, crate::view::ControlState) {
        (
            crate::view::ControlState::NONE,
            crate::view::ControlState::NONE,
        )
    }
    fn editor(&self) -> Option<crate::input::edit::Editor> {
        None
    }
    fn editor_geometry(&self, _rect: Rect, _inset: Insets) -> Option<crate::text::TextGeometry> {
        None
    }
    fn sync_state(&mut self) -> ContentChanges {
        ContentChanges::empty()
    }
    /// The concrete implementation; two equal tags may update each other.
    fn tag(&self) -> TypeId {
        Any::type_id(self)
    }

    /// Apply every field of a description with this content's tag and report its effects.
    fn update(&mut self, new: Box<dyn RuntimeContent>) -> ContentChanges;

    /// Measure this content for the given offer.
    fn measure(&mut self, ctx: &mut MeasureCtx<'_>) -> Measured;

    /// The lines this content laid out last; placement and paint read them.
    fn inline_layout(&self) -> Option<&Arc<InlineLayout>> {
        None
    }

    /// How the lines want their wrap width reported, once the box is known.
    fn wrap_width(&self) -> Option<WrapWidth> {
        None
    }

    /// Draw what this content owns, on top of the element's own shapes.
    fn paint(&self, ctx: &mut PaintCtx<'_>);

    /// Refine a hit the element's box and clip already accepted.
    fn hit_test(&self, _rect: Rect, _point: Point) -> bool {
        true
    }

    /// Adjust the declared size class, if this content has a line-box floor.
    fn size_class(&self, size_class: SizeClass) -> SizeClass {
        size_class
    }

    /// How this content takes the pointer; the engine's disabled and pass-through rules
    /// already applied when this is asked.
    fn hit_behavior(&self, _sense: Sense) -> HitBehavior {
        HitBehavior::Opaque
    }

    fn has_inline_holder(&self, _child: Id) -> bool {
        false
    }

    /// Place inline holders after the leaf's final rect is known.
    fn place_holders(&self, _ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
        Vec::new()
    }

    /// Recover the concrete type after the store took the content out for measuring.
    fn into_any(self: Box<Self>) -> Box<dyn Any>;

    fn state(&self) -> &dyn Any;

    fn apply_style(&mut self, _styles: &ContentStyles<'_>) -> ContentChanges {
        ContentChanges::empty()
    }
}

trait ContentDescription {
    fn mount(self: Rc<Self>) -> Box<dyn RuntimeContent>;
}

impl<C: Content> ContentDescription for C {
    fn mount(self: Rc<Self>) -> Box<dyn RuntimeContent> {
        let state = self.create_state();
        Box::new(MountedContent {
            description: self,
            state,
        })
    }
}

#[derive(Clone)]
pub(crate) struct ContentValue(Rc<dyn ContentDescription>);

impl ContentValue {
    pub(crate) fn new(content: impl Content) -> Self {
        Self(Rc::new(content))
    }

    pub(crate) fn mount(&self) -> Box<dyn RuntimeContent> {
        Rc::clone(&self.0).mount()
    }
}

struct MountedContent<C: Content> {
    description: Rc<C>,
    state: C::State,
}

impl<C: Content> RuntimeContent for MountedContent<C> {
    fn style_parts(&self) -> &[StylePart] {
        self.description.style_parts()
    }

    fn presentation_states(&self) -> (crate::view::ControlState, crate::view::ControlState) {
        self.description.presentation_states(&self.state)
    }
    fn editor(&self) -> Option<crate::input::edit::Editor> {
        self.description.editor(&self.state)
    }

    fn editor_geometry(&self, rect: Rect, inset: Insets) -> Option<crate::text::TextGeometry> {
        self.description.editor_geometry(&self.state, rect, inset)
    }

    fn sync_state(&mut self) -> ContentChanges {
        self.description.sync_state(&mut self.state)
    }
    fn tag(&self) -> TypeId {
        TypeId::of::<C>()
    }

    fn update(&mut self, new: Box<dyn RuntimeContent>) -> ContentChanges {
        let Ok(new) = new.into_any().downcast::<Self>() else {
            return ContentChanges::all();
        };
        let changed = new
            .description
            .update_state(&self.description, &mut self.state);
        self.description = new.description;
        changed
    }

    fn measure(&mut self, ctx: &mut MeasureCtx<'_>) -> Measured {
        self.description.measure(&mut self.state, ctx)
    }

    fn inline_layout(&self) -> Option<&Arc<InlineLayout>> {
        self.description.inline_layout(&self.state)
    }

    fn wrap_width(&self) -> Option<WrapWidth> {
        self.description.wrap_width(&self.state)
    }

    fn paint(&self, ctx: &mut PaintCtx<'_>) {
        self.description.paint(&self.state, ctx)
    }

    fn hit_test(&self, rect: Rect, point: Point) -> bool {
        self.description.hit_test(&self.state, rect, point)
    }

    fn size_class(&self, size_class: SizeClass) -> SizeClass {
        self.description.size_class(&self.state, size_class)
    }

    fn hit_behavior(&self, sense: Sense) -> HitBehavior {
        self.description.hit_behavior(&self.state, sense)
    }

    fn has_inline_holder(&self, child: Id) -> bool {
        self.description.has_inline_holder(&self.state, child)
    }

    fn place_holders(&self, ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
        self.description.place_holders(&self.state, ctx)
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn state(&self) -> &dyn Any {
        &self.state
    }

    fn apply_style(&mut self, styles: &ContentStyles<'_>) -> ContentChanges {
        self.description.apply_style(&mut self.state, styles)
    }
}

/// Update matching content in place; replacement conservatively affects every phase.
pub(crate) fn update_content(
    slot: &mut Option<Box<dyn RuntimeContent>>,
    new: Option<Box<dyn RuntimeContent>>,
) -> ContentChanges {
    if let Some(new) = new {
        if let Some(current) = slot.as_mut()
            && current.tag() == new.tag()
        {
            return current.update(new);
        }
        *slot = Some(new);
        return ContentChanges::all();
    }
    if slot.take().is_some() {
        ContentChanges::all()
    } else {
        ContentChanges::empty()
    }
}

/// A text leaf: one styled block and the ink its glyphs are drawn in.
///
/// The lines the last measure produced are retained here, not on the element: they are
/// this content's own layout output, and paint draws exactly them.
pub struct Paragraph {
    declared: Arc<TextBlock>,
    stated: Vec<StatedTextStyle>,
    ink: Color,
    nowrap: bool,
}

/// Resolved paragraph values and caches owned by one mounted paragraph.
pub struct ParagraphState {
    /// The block the builder declared; [`Self::block`] is derived from it.
    declared: Arc<TextBlock>,
    /// Which font fields each declared run stated itself, aligned with `declared.runs`.
    stated: Vec<StatedTextStyle>,
    /// The block as painted, after inline and sheet text declarations applied.
    block: Arc<TextBlock>,
    ink: Color,
    /// The ink the builder declared, so a sheet colour is not read back as a change.
    declared_ink: Color,
    /// The builder's one-line demand, before a sheet declares `white-space`.
    declared_nowrap: bool,
    nowrap: bool,
    lines: Option<Arc<InlineLayout>>,
    wrap_width: Option<WrapWidth>,
}

impl Paragraph {
    pub fn new(block: TextBlock, ink: Color) -> Self {
        let stated = vec![StatedTextStyle::ALL; block.runs.len()];
        Self::with_stated(block, ink, stated)
    }

    /// A paragraph whose runs record which font fields their author stated.
    pub(crate) fn with_stated(block: TextBlock, ink: Color, stated: Vec<StatedTextStyle>) -> Self {
        let block = Arc::new(block);
        Self {
            declared: block,
            stated,
            ink,
            nowrap: false,
        }
    }

    /// Lay the text out on one line, overflowing instead of wrapping.
    pub fn nowrap(mut self) -> Self {
        self.nowrap = true;
        self
    }
}

impl ParagraphState {
    /// Recolour this paragraph without replacing its measured block.
    ///
    /// Ink is a paint input, not a layout input: the measured lines stay, so a colour
    /// applied after layout does not hide the text until the next measure. `None` restores
    /// the colour the builder declared, so a rule that stopped applying leaves nothing.
    pub fn set_ink(&mut self, ink: Option<Color>) {
        self.ink = ink.unwrap_or(self.declared_ink);
    }

    /// Settle a paragraph text declaration over the declared block.
    ///
    /// A font or line-height field applies only to a run whose author did not state it,
    /// so a span's own size or weight survives a sheet that styles the paragraph. Fields
    /// the declaration leaves unset restore the declared block; the measured lines are
    /// dropped by the caller's dirty mark, not here.
    pub fn apply_text_style(&mut self, style: &crate::style::TextStyleValues) -> bool {
        let nowrap = style
            .white_space
            .map_or(self.declared_nowrap, |white| white == WhiteSpace::Nowrap);
        let mut block = (*self.declared).clone();
        if let Some(overflow_wrap) = style.overflow_wrap {
            block.overflow_wrap = overflow_wrap;
        }
        if let Some(decorations) = &style.decoration {
            block.decorations = decorations.clone();
        }
        if let Some(align) = style.align {
            block.align = align;
        }
        if let Some(indent) = style.indent {
            block.indent = indent;
        }
        if let Some(limit) = style.line_limit {
            block.max_lines = match limit {
                LineLimit::None => None,
                LineLimit::Lines(lines) => Some(lines),
            };
        }
        let runs = block
            .runs
            .iter_mut()
            .zip(self.stated.iter().copied())
            .map(|(run, stated)| (&mut run.style, stated));
        let base = block
            .base_style
            .iter_mut()
            .map(|font| (font, StatedTextStyle::NONE));
        for (font, stated) in base.chain(runs) {
            if !stated.size
                && let Some(size) = style.size
            {
                font.size = size;
            }
            if !stated.weight
                && let Some(weight) = style.weight
            {
                font.weight = weight;
            }
            if !stated.italic
                && let Some(italic) = style.italic
            {
                font.italic = italic;
            }
            if !stated.family
                && let Some(family) = style.family
            {
                font.family = family;
            }
            if !stated.variations
                && let Some(variations) = style.variations
            {
                font.variations = variations;
            }
            if !stated.features
                && let Some(features) = &style.features
            {
                font.features = features.clone();
            }
            if let Some(kerning) = style.kerning {
                font.features = kerning.features(font.features.clone());
            }
            if let Some(ligatures) = style.font_variant_ligatures {
                font.features = ligatures.features(font.features.clone());
            }
            if let Some(caps) = style.font_variant_caps {
                font.features = caps.features(font.features.clone());
            }
            if let Some(numeric) = style.font_variant_numeric {
                font.features = numeric.features(font.features.clone());
            }
            if let Some(east_asian) = style.font_variant_east_asian {
                font.features = east_asian.features(font.features.clone());
            }
            if let Some(position) = style.font_variant_position {
                font.features = position.features(font.features.clone());
            }
            if !stated.letter_spacing
                && let Some(spacing) = style.letter_spacing
            {
                font.letter_spacing = spacing;
            }
            if !stated.word_spacing
                && let Some(spacing) = style.word_spacing
            {
                font.word_spacing = spacing;
            }
            if !stated.line_height
                && let Some(height) = style.line_height
            {
                font.line_height = height;
            }
        }
        if *self.block == block && nowrap == self.nowrap {
            return false;
        }
        self.block = Arc::new(block);
        self.nowrap = nowrap;
        true
    }

    /// The block this paragraph draws; tests read it to name the declared text.
    #[cfg(test)]
    pub(crate) fn block(&self) -> &Arc<TextBlock> {
        &self.block
    }

    #[cfg(test)]
    pub(crate) fn ink(&self) -> Color {
        self.ink
    }
}

impl Content for Paragraph {
    type State = ParagraphState;

    fn create_state(&self) -> Self::State {
        ParagraphState {
            declared: Arc::clone(&self.declared),
            stated: self.stated.clone(),
            block: Arc::clone(&self.declared),
            ink: self.ink,
            declared_ink: self.ink,
            declared_nowrap: self.nowrap,
            nowrap: self.nowrap,
            lines: None,
            wrap_width: None,
        }
    }

    fn update_state(&self, previous: &Self, state: &mut Self::State) -> ContentChanges {
        let mut changed = ContentChanges::empty();
        if !Arc::ptr_eq(&self.declared, &previous.declared) && *self.declared != *previous.declared
        {
            state.declared = Arc::clone(&self.declared);
            state.stated = self.stated.clone();
            state.block = Arc::clone(&self.declared);
            state.lines = None;
            state.wrap_width = None;
            changed |= ContentChanges::LAYOUT | ContentChanges::PAINT;
        }
        if self.stated != previous.stated {
            state.stated = self.stated.clone();
            changed |= ContentChanges::LAYOUT | ContentChanges::PAINT;
        }
        if self.ink != previous.ink {
            state.declared_ink = self.ink;
            state.ink = self.ink;
            changed |= ContentChanges::PAINT;
        }
        if self.nowrap != previous.nowrap {
            state.declared_nowrap = self.nowrap;
            state.nowrap = self.nowrap;
            changed |= ContentChanges::LAYOUT | ContentChanges::PAINT;
        }
        changed
    }

    fn measure(&self, state: &mut Self::State, ctx: &mut MeasureCtx<'_>) -> Measured {
        let (measured, lines, wrap) = measure_block(&mut state.block, state.nowrap, ctx);
        state.lines = Some(lines);
        state.wrap_width = Some(wrap);
        measured
    }

    fn inline_layout<'state>(
        &self,
        state: &'state Self::State,
    ) -> Option<&'state Arc<InlineLayout>> {
        state.lines.as_ref()
    }

    fn wrap_width(&self, state: &Self::State) -> Option<WrapWidth> {
        state.wrap_width
    }

    fn paint(&self, state: &Self::State, ctx: &mut PaintCtx<'_>) {
        let wrap = resolve_wrap_width(state.wrap_width, ctx.rect.size.w, ctx.padding);
        // A cache the frame did not refresh is filled by the text pass itself; text is
        // never dropped because its measured lines are stale or absent.
        push_text(
            ctx,
            &state.block,
            ctx.color.unwrap_or(state.ink),
            state.lines.clone(),
            wrap,
            None,
            None,
            None,
        );
    }

    fn size_class(&self, _state: &Self::State, size_class: SizeClass) -> SizeClass {
        text_size_class(size_class)
    }

    fn hit_behavior(&self, _state: &Self::State, sense: Sense) -> HitBehavior {
        text_hit_behavior(sense)
    }

    fn has_inline_holder(&self, state: &Self::State, child: Id) -> bool {
        state
            .block
            .atoms
            .iter()
            .any(|atom| atom.holder == Some(child))
    }

    fn place_holders(&self, state: &Self::State, ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
        place_text_holders(&state.block, ctx)
    }

    fn apply_style(&self, state: &mut Self::State, styles: &ContentStyles<'_>) -> ContentChanges {
        let old_ink = state.ink;
        state.set_ink(styles.own.ink);
        let mut changes = ContentChanges::empty();
        if old_ink != state.ink {
            changes |= ContentChanges::PAINT;
        }
        if state.apply_text_style(&styles.own.text) {
            changes |= ContentChanges::LAYOUT | ContentChanges::PAINT;
        }
        changes
    }
}

/// A text leaf's height hint is its line box, so it is a floor for one line and never a
/// ceiling on the block.
pub(crate) fn text_size_class(sc: SizeClass) -> SizeClass {
    let h = &sc.height;
    let min = match h.min {
        crate::layout::Len::Px(value) => value,
        _ => 0.0,
    };
    if h.sizing != Sizing::Fit || !h.hint.is_finite() || h.hint <= min {
        return sc;
    }
    // Making the hint the minimum leaves the derived maximum open (`sizes()` only caps
    // a hint it can shrink to).
    SizeClass {
        height: AxisSize {
            min: crate::layout::Len::Px(h.hint),
            min_stated: h.min_stated,
            ..h.clone()
        },
        ..sc
    }
}

/// Only text that asked to be selectable takes the pointer; a label stays inert so it
/// cannot steal the click of the control it sits in.
pub(crate) fn text_hit_behavior(sense: Sense) -> HitBehavior {
    if sense.contains(Sense::SELECT) {
        HitBehavior::Opaque
    } else {
        HitBehavior::Ignore
    }
}

pub(crate) fn measure_block(
    block: &mut Arc<TextBlock>,
    nowrap: bool,
    ctx: &mut MeasureCtx<'_>,
) -> (Measured, Arc<InlineLayout>, WrapWidth) {
    let pad = ctx.box_model.padding.resolve_width_or_zero(ctx.available.w);
    let inset = ctx.box_model.inset(ctx.available.w);
    let pad_w = pad.left + pad.right;
    let pad_h = pad.top + pad.bottom;
    // Wrap at the width this node can actually occupy; the painter reuses it. A `nowrap`
    // node ignores the room it was given: a single-line editor scrolls.
    // `available` is the outer space the parent offers; the content box is that minus
    // border and padding, and a declared max caps the content box itself.
    let inner = ((ctx.available.w - inset.left - inset.right).max(0.0)).min(ctx.decl_max.w);
    let wrap = if nowrap { f32::INFINITY } else { inner };
    // A holder's measured size is the box its atom reserves, so it is measured before the
    // line breaks; the atom keeps the answer the painter reads.
    let holders: Vec<(usize, Id)> = block
        .atoms
        .iter()
        .enumerate()
        .filter_map(|(index, atom)| atom.holder.map(|id| (index, id)))
        .collect();
    for (index, id) in holders {
        let Some(child) = ctx.host.find_child(id) else {
            continue;
        };
        let res = ctx
            .host
            .measure_child(child, Constraints::loose(Size::new(wrap, f32::INFINITY)));
        if let Some(atom) = Arc::make_mut(block).atoms.get_mut(index) {
            atom.size = res.size;
            // A container reports no baseline; CSS gives it its bottom edge.
            atom.baseline = if res.baseline > 0.0 {
                res.baseline
            } else {
                res.size.h
            };
        }
    }
    let layout = ctx.host.shape(block, wrap);
    let mut size = layout.size();
    if nowrap {
        // A one-line node still reports the box it declared, or a wide line would be
        // centred on its narrow parent and start off-screen. `inner` already carries the
        // declared fixed/max width; the hint must not cap the line here, because a hug
        // axis that states nothing (`hug(0, 0)`) uses zero only as its starting point.
        size.w = size.w.min(inner);
    }
    let (min_c, max_c) = ctx.host.intrinsic(block);
    // A nowrap line cannot be broken: its floor is the capped line itself.
    let (mut min_c, mut max_c) = if nowrap {
        (Size::new(size.w, min_c.h), Size::new(size.w, max_c.h))
    } else {
        (min_c, max_c)
    };
    // The declared height hint is the author's line box; glyphs sit inside it.
    let hint = ctx.size_class.height.hint;
    let line_hint = if hint.is_finite() && hint > 0.0 {
        hint
    } else {
        0.0
    };
    // The block is as tall as the lines it wrapped into: min/max-content heights belong
    // to the axis that picks the breaks, not to the height axis.
    let content = Size::new(size.w + pad_w, size.h.max(line_hint) + pad_h);
    min_c.w += pad_w;
    max_c.w += pad_w;
    min_c.h = content.h;
    max_c.h = content.h;
    (
        Measured {
            content,
            min: min_c,
            max: max_c,
            baseline: pad.top + layout.baseline,
        },
        layout,
        // Alignment reads the final content width, so an end-aligned nowrap line ends at
        // the cell's far edge instead of starting at its near one.
        if nowrap {
            WrapWidth::UsedMinusPadding
        } else {
            WrapWidth::Exact(wrap)
        },
    )
}

pub(crate) fn place_text_holders(block: &TextBlock, ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
    let Some(layout) = ctx.inline else {
        return Vec::new();
    };
    let origin = Point::new(
        ctx.rect.origin.x + ctx.inset.left,
        ctx.rect.origin.y + ctx.inset.top,
    );
    let mut jobs = Vec::new();
    for (index, line) in layout.lines.iter().enumerate() {
        if line.atoms.is_empty() {
            continue;
        }
        // The origin comes from the same call the painter uses, so a widget lands
        // exactly where the glyphs and the caret think its line starts.
        let line_origin = layout.line_origin(
            index,
            origin,
            ctx.rect.size.h,
            ctx.wrap_width,
            block.edges(),
            block.align,
        );
        for atom in &line.atoms {
            // Identity stays on the block, not on the layout: the measurer shares one
            // layout between nodes whose text and geometry match, and those nodes hold
            // different children.
            let Some(id) = block.atom_at(atom.at).and_then(|atom| atom.holder) else {
                continue;
            };
            if let Some(child) = (ctx.find_child)(id) {
                jobs.push((child, atom.rect(line_origin)));
            }
        }
    }
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::TextStyleValues;
    use crate::text::{
        Decoration, DecorationLines, Family, Features, FontVariantLigatures, FontVariantNumeric,
        GenericFamily, LineHeight, TextAlign, TextBlock, TextDecoration, TextDecorationStyle,
        TextRun, TextStyle, Variations, Weight,
    };

    fn paragraph(text: &str, ink: Color) -> Paragraph {
        Paragraph::new(
            TextBlock {
                runs: vec![TextRun::new(text, TextStyle::new(14.0))],
                ..TextBlock::default()
            },
            ink,
        )
    }

    #[test]
    fn shared_content_descriptions_keep_instance_state_independent() {
        let description = ContentValue::new(paragraph("shared", Color::BLACK));
        let mut first = description.mount();
        let second = description.mount();
        first.apply_style(&ContentStyles {
            own: ContentStyle {
                text: TextStyleValues::default(),
                ink: Some(Color::WHITE),
                ..Default::default()
            },
            parts: &[],
        });
        let first_state = first.state().downcast_ref::<ParagraphState>().unwrap();
        let second_state = second.state().downcast_ref::<ParagraphState>().unwrap();
        assert_eq!(first_state.ink(), Color::WHITE);
        assert_eq!(second_state.ink(), Color::BLACK);
        assert!(Arc::ptr_eq(&first_state.declared, &second_state.declared));
        let next = ContentValue::new(paragraph("next", Color::WHITE));
        assert!(first.update(next.mount()).needs_layout());
        let first_state = first.state().downcast_ref::<ParagraphState>().unwrap();
        assert_eq!(first_state.block().flatten().0, "next");
        assert_eq!(second_state.block().flatten().0, "shared");
    }

    /// A diff must carry every declared field before it reports a change: the first
    /// difference is not a reason to leave the rest of the payload stale.
    #[test]
    fn content_diff_updates_every_group_before_returning() {
        let current = paragraph("old", Color::BLACK);
        let next = paragraph("new", Color::WHITE);
        let mut state = current.create_state();
        assert!(
            next.update_state(&current, &mut state).needs_layout(),
            "a changed payload reports it"
        );
        let current = state;
        assert_eq!(current.block().flatten().0, "new", "the block moved");
        assert_eq!(
            current.ink(),
            Color::WHITE,
            "the ink moved even though the block differed first"
        );
    }

    fn two_runs_with_stated_size() -> ParagraphState {
        let block = TextBlock {
            base_style: Some(TextStyle::new(16.0)),
            runs: vec![
                TextRun::new("a", TextStyle::new(12.0)),
                TextRun::new("b", TextStyle::new(10.0)),
            ],
            ..TextBlock::default()
        };
        let stated = vec![
            StatedTextStyle::NONE,
            StatedTextStyle {
                size: true,
                ..StatedTextStyle::NONE
            },
        ];
        Paragraph::with_stated(block, Color::BLACK, stated).create_state()
    }

    /// A sheet paragraph style is the inherited value, so it settles every field a run
    /// did not state itself and leaves that run's own choice alone.
    #[test]
    fn a_paragraph_style_overrides_only_unstated_run_fields() {
        let mut paragraph = two_runs_with_stated_size();
        let style = TextStyleValues {
            size: Some(20.0),
            weight: Some(Weight::BOLD),
            italic: Some(true),
            family: Some(GenericFamily::Monospace.into()),
            variations: Some(Variations::NONE.optical_size(22.0).fill(1.0)),
            features: Some(Features::NONE.with(*b"tnum", 1)),
            font_variant_ligatures: Some(FontVariantLigatures::NO_COMMON_LIGATURES),
            font_variant_numeric: Some(
                FontVariantNumeric::TABULAR_NUMS.with(FontVariantNumeric::SLASHED_ZERO),
            ),
            letter_spacing: Some(1.5),
            line_height: Some(LineHeight::Px(30.0)),
            ..TextStyleValues::default()
        };
        assert!(paragraph.apply_text_style(&style));

        let base = paragraph.block().base_style.as_ref().unwrap();
        assert_eq!(base.size, 20.0);
        assert_eq!(base.weight, Weight::BOLD);
        assert_eq!(base.family, Family::Generic(GenericFamily::Monospace));
        assert_eq!(base.line_height, LineHeight::Px(30.0));
        assert_eq!(base.features, paragraph.block().runs[0].style.features);
        let runs = &paragraph.block().runs;
        assert_eq!(runs[0].style.size, 20.0, "the unstated run takes the size");
        assert_eq!(runs[1].style.size, 10.0, "the stated size survives");
        for run in runs {
            assert_eq!(run.style.weight, Weight::BOLD);
            assert!(run.style.italic);
            assert_eq!(run.style.family, Family::Generic(GenericFamily::Monospace));
            assert_eq!(
                run.style.variations,
                Variations::NONE.optical_size(22.0).fill(1.0)
            );
            assert_eq!(
                run.style.features.as_slice(),
                &[
                    crate::text::FontFeature::new(*b"tnum", 1),
                    crate::text::FontFeature::new(*b"liga", 0),
                    crate::text::FontFeature::new(*b"clig", 0),
                    crate::text::FontFeature::new(*b"zero", 1),
                ],
                "variants add switches without replacing the stated `tnum`"
            );
            assert_eq!(run.style.letter_spacing, 1.5);
            assert_eq!(run.style.line_height, LineHeight::Px(30.0));
        }
        assert!(
            !paragraph.apply_text_style(&style),
            "re-applying the same style reports no change"
        );
        assert!(paragraph.apply_text_style(&TextStyleValues::default()));
        assert_eq!(paragraph.block().base_style, Some(TextStyle::new(16.0)));
        assert_eq!(paragraph.block().runs[0].style.size, 12.0);
        paragraph.stated.fill(StatedTextStyle::ALL);
        let original = paragraph.block().clone();
        assert!(paragraph.apply_text_style(&TextStyleValues {
            size: Some(20.0),
            ..TextStyleValues::default()
        }));
        assert_eq!(paragraph.block().runs, original.runs);
        assert_eq!(paragraph.block().base_style.as_ref().unwrap().size, 20.0);
        let mut measure = crate::layout::engine::MonospaceMeasure::default();
        let measured = crate::layout::engine::TextMeasure::layout(
            &mut measure,
            paragraph.block(),
            f32::INFINITY,
        );
        let expected_base = TextBlock {
            base_style: paragraph.block().base_style.clone(),
            ..TextBlock::default()
        };
        let base =
            crate::layout::engine::TextMeasure::layout(&mut measure, &expected_base, f32::INFINITY);
        assert_eq!(measured.height, base.height);
        assert_eq!(measured.baseline, base.baseline);
        assert!(measured.width > base.width);
    }

    #[test]
    fn sheet_decorations_coexist_with_run_decorations_and_restore_when_removed() {
        let mut stated_run = TextRun::new("b", TextStyle::new(10.0));
        stated_run.underline = Decoration::Double;
        let block = TextBlock {
            runs: vec![TextRun::new("a", TextStyle::new(12.0)), stated_run],
            ..TextBlock::default()
        };
        let stated = vec![
            StatedTextStyle::NONE,
            StatedTextStyle {
                underline: true,
                ..StatedTextStyle::NONE
            },
        ];
        let mut paragraph = Paragraph::with_stated(block, Color::BLACK, stated).create_state();
        let style = TextStyleValues {
            decoration: Some(Arc::from([TextDecoration {
                lines: DecorationLines {
                    underline: true,
                    line_through: true,
                },
                style: TextDecorationStyle::Wavy,
                font: TextStyle::new(18.0),
                color: Color::WHITE,
            }])),
            ..TextStyleValues::default()
        };
        assert!(paragraph.apply_text_style(&style));

        let runs = &paragraph.block().runs;
        assert_eq!(runs[0].underline, Decoration::None);
        assert_eq!(runs[0].strikethrough, Decoration::None);
        assert_eq!(
            runs[1].underline,
            Decoration::Double,
            "a span's own decoration survives"
        );
        assert_eq!(runs[1].strikethrough, Decoration::None);
        assert_eq!(
            paragraph.block().decorations.as_ref(),
            style.decoration.as_deref().unwrap()
        );
        assert!(!paragraph.apply_text_style(&style));
        assert!(paragraph.apply_text_style(&TextStyleValues::default()));
        assert!(paragraph.block().decorations.is_empty());
        assert_eq!(paragraph.block().runs[1].underline, Decoration::Double);
    }

    /// Paragraph-level fields follow the declaration and fall back to the builder's
    /// block when the sheet stops stating them.
    #[test]
    fn paragraph_layout_fields_settle_and_restore() {
        let mut paragraph = two_runs_with_stated_size();
        let style = TextStyleValues {
            align: Some(TextAlign::Center),
            indent: Some(-4.0),
            line_limit: Some(LineLimit::Lines(2)),
            white_space: Some(WhiteSpace::Nowrap),
            ..TextStyleValues::default()
        };
        assert!(paragraph.apply_text_style(&style));
        let block = paragraph.block();
        assert_eq!(block.align, TextAlign::Center);
        assert_eq!(block.indent, -4.0);
        assert_eq!(block.max_lines, Some(2));
        assert!(paragraph.nowrap, "white-space governs the measured wrap");

        assert!(paragraph.apply_text_style(&TextStyleValues::default()));
        let block = paragraph.block();
        assert_eq!(block.align, TextAlign::Start);
        assert_eq!(block.indent, 0.0);
        assert_eq!(block.max_lines, None);
        assert!(!paragraph.nowrap, "the builder did not demand one line");
    }
}
