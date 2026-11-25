//! The open content protocol and the measurement context layout hands it.
//!
//! A content implementation says how a leaf measures and, once the paint pass is
//! migrated, how it draws. The engine never matches a content kind; text, glyph
//! lists, images and application content all implement this trait.

use std::any::{Any, TypeId};
use std::sync::Arc;

use crate::draw::{DrawList, MathPrim, TextPrim};
use crate::geom::{Color, Insets, Point, Rect, Size};
use crate::hit::HitBehavior;
use crate::id::{Id, NodeId};
use crate::layout::{AxisSize, BoxModel, Constraints, MeasureResult, SizeClass, Sizing};
use crate::sense::Sense;
use crate::text::{InlineLayout, TextBlock};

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
    pub box_model: BoxModel,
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
    caret: Option<crate::draw::Caret>,
    selection: Option<crate::selection::SelectionPrim>,
    composing: Option<std::ops::Range<usize>>,
) {
    let pad = ctx.padding;
    ctx.list.push_text(
        ctx.owner,
        TextPrim {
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
    );
}

/// Emit one formula, positioned in the content box.
pub(crate) fn push_math(
    ctx: &mut PaintCtx<'_>,
    formula: &Arc<crate::math::Formula>,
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

/// The open implementation of what an element's content is.
///
/// Containers have no content. A leaf such as a paragraph, a glyph list or an
/// image implements this trait; so does application content. The engine does
/// not keep a content enum and never branches on a content type.
pub trait Content: Any {
    /// The concrete implementation; two equal tags may `diff` each other.
    fn tag(&self) -> TypeId {
        Any::type_id(self)
    }

    /// Take the fields of `new`, which has this content's tag; returns whether the visual
    /// output changed. A diff never stops early: every declared field is updated.
    fn diff(&mut self, new: Box<dyn Content>) -> bool;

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

    /// Place inline holders after the leaf's final rect is known.
    fn place_holders(&self, _ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
        Vec::new()
    }

    /// Recover the concrete type after the store took the content out for measuring.
    fn into_any(self: Box<Self>) -> Box<dyn Any>;

    /// Borrow the concrete type for a pass that only needs to read or adjust it.
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Move `new` into `slot`, diffing when both sides are the same content type.
///
/// Returns whether the visual output changed. A tag mismatch replaces the content: a
/// typed diff cannot run across types.
pub(crate) fn install(slot: &mut Option<Box<dyn Content>>, new: Option<Box<dyn Content>>) -> bool {
    if let Some(new) = new {
        if let Some(current) = slot.as_mut()
            && current.tag() == new.tag()
        {
            return current.diff(new);
        }
        *slot = Some(new);
        return true;
    }
    slot.take().is_some()
}

/// A text leaf: one styled block and the ink its glyphs are drawn in.
///
/// The lines the last measure produced are retained here, not on the element: they are
/// this content's own layout output, and paint draws exactly them.
pub struct Paragraph {
    /// The block the builder declared; [`Self::block`] is derived from it.
    declared: Arc<TextBlock>,
    /// The block as painted, after inline and sheet text declarations applied.
    block: Arc<TextBlock>,
    ink: Color,
    /// The ink the builder declared, so a sheet colour is not read back as a change.
    declared_ink: Color,
    nowrap: bool,
    lines: Option<Arc<InlineLayout>>,
    wrap_width: Option<WrapWidth>,
}

impl Paragraph {
    pub fn new(block: TextBlock, ink: Color) -> Self {
        let block = Arc::new(block);
        Self {
            declared: Arc::clone(&block),
            block,
            ink,
            declared_ink: ink,
            nowrap: false,
            lines: None,
            wrap_width: None,
        }
    }

    /// Lay the text out on one line, overflowing instead of wrapping.
    pub fn nowrap(mut self) -> Self {
        self.nowrap = true;
        self
    }

    /// Recolour this paragraph without replacing its measured block.
    ///
    /// Ink is a paint input, not a layout input: the measured lines stay, so a colour
    /// applied after layout does not hide the text until the next measure. `None` restores
    /// the colour the builder declared, so a rule that stopped applying leaves nothing.
    pub fn set_ink(&mut self, ink: Option<Color>) {
        self.ink = ink.unwrap_or(self.declared_ink);
    }

    /// Apply an inline text declaration to every run, and report whether a run's
    /// metrics moved. A field left `None` restores the declared run, and the measured
    /// lines are not dropped here: the caller marks the node for a fresh measure, and
    /// paint re-lays out if the cache is ever absent.
    pub fn set_decl(&mut self, size: Option<f32>, weight: Option<crate::text::Weight>) -> bool {
        // Compare the runs against the values they should settle at, so a field that
        // stopped being declared still counts as a move away from a previous override.
        let moved = self.block.runs.len() != self.declared.runs.len()
            || self
                .block
                .runs
                .iter()
                .zip(self.declared.runs.iter())
                .any(|(run, declared)| {
                    run.style.size != size.unwrap_or(declared.style.size)
                        || run.style.weight != weight.unwrap_or(declared.style.weight)
                });
        if !moved {
            return false;
        }
        // Rebuilt from the declared block, never from the previous pass's result.
        let mut block = (*self.declared).clone();
        for run in &mut block.runs {
            if let Some(size) = size {
                run.style.size = size;
            }
            if let Some(weight) = weight {
                run.style.weight = weight;
            }
        }
        self.block = Arc::new(block);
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
    fn diff(&mut self, new: Box<dyn Content>) -> bool {
        // The reconciler diffs only matching tags; a stray mismatch still replaces.
        let Ok(new) = new.into_any().downcast::<Paragraph>() else {
            return true;
        };
        let new = *new;
        let mut changed = false;
        // Compare against the previous declaration, not the resolved block: the style
        // pass rewrites ink and metrics on the retained one, and reading those back as a
        // change would re-measure the text on every pass.
        if !Arc::ptr_eq(&self.declared, &new.declared) && *self.declared != *new.declared {
            self.declared = Arc::clone(&new.declared);
            self.block = Arc::clone(&new.declared);
            // The lines describe the previous block; a fresh measure replaces them.
            self.lines = None;
            self.wrap_width = None;
            changed = true;
        }
        if self.declared_ink != new.declared_ink {
            self.declared_ink = new.declared_ink;
            self.ink = new.declared_ink;
            changed = true;
        }
        if self.nowrap != new.nowrap {
            self.nowrap = new.nowrap;
            changed = true;
        }
        changed
    }

    fn measure(&mut self, ctx: &mut MeasureCtx<'_>) -> Measured {
        let (measured, lines, wrap) = measure_block(&mut self.block, self.nowrap, ctx);
        self.lines = Some(lines);
        self.wrap_width = Some(wrap);
        measured
    }

    fn inline_layout(&self) -> Option<&Arc<InlineLayout>> {
        self.lines.as_ref()
    }

    fn wrap_width(&self) -> Option<WrapWidth> {
        self.wrap_width
    }

    fn paint(&self, ctx: &mut PaintCtx<'_>) {
        let wrap = resolve_wrap_width(self.wrap_width, ctx.rect.size.w, ctx.padding);
        // A cache the frame did not refresh is filled by the text pass itself; text is
        // never dropped because its measured lines are stale or absent.
        push_text(
            ctx,
            &self.block,
            self.ink,
            self.lines.clone(),
            wrap,
            None,
            None,
            None,
        );
    }

    fn size_class(&self, size_class: SizeClass) -> SizeClass {
        text_size_class(size_class)
    }

    fn hit_behavior(&self, sense: Sense) -> HitBehavior {
        text_hit_behavior(sense)
    }

    fn place_holders(&self, ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
        place_text_holders(&self.block, ctx)
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// A text leaf's height hint is its line box, so it is a floor for one line and never a
/// ceiling on the block.
pub(crate) fn text_size_class(sc: SizeClass) -> SizeClass {
    let h = sc.height;
    if h.sizing != Sizing::Fit || !h.hint.is_finite() || h.hint <= h.min {
        return sc;
    }
    // Making the hint the minimum leaves the derived maximum open (`sizes()` only caps
    // a hint it can shrink to).
    SizeClass {
        height: AxisSize { min: h.hint, ..h },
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
    let pad = ctx.box_model.padding;
    let pad_w = pad.left + pad.right;
    let pad_h = pad.top + pad.bottom;
    // Wrap at the width this node can actually occupy; the painter reuses it. A `nowrap`
    // node ignores the room it was given: a single-line editor scrolls.
    let inner = (ctx.available.w.min(ctx.decl_max.w) - pad_w).max(0.0);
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
        // centred on its narrow parent and start off-screen.
        size.w = size
            .w
            .min((ctx.size_class.width.hint - pad_w).max(0.0))
            .min(inner);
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

pub(crate) fn place_text_holders(
    block: &TextBlock,
    ctx: &PlaceCtx<'_>,
) -> Vec<(NodeId, Rect)> {
    let Some(layout) = ctx.inline else {
        return Vec::new();
    };
    let origin = Point::new(
        ctx.rect.origin.x + ctx.box_model.padding.left,
        ctx.rect.origin.y + ctx.box_model.padding.top,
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
    use crate::text::{TextBlock, TextRun, TextStyle};

    fn paragraph(text: &str, ink: Color) -> Paragraph {
        Paragraph::new(
            TextBlock {
                runs: vec![TextRun::new(text, TextStyle::new(14.0))],
                ..TextBlock::default()
            },
            ink,
        )
    }

    /// A diff must carry every declared field before it reports a change: the first
    /// difference is not a reason to leave the rest of the payload stale.
    #[test]
    fn content_diff_updates_every_group_before_returning() {
        let mut current = paragraph("old", Color::BLACK);
        let next = paragraph("new", Color::WHITE);
        assert!(current.diff(Box::new(next)), "a changed payload reports it");
        assert_eq!(current.block().flatten().0, "new", "the block moved");
        assert_eq!(
            current.ink(),
            Color::WHITE,
            "the ink moved even though the block differed first"
        );
    }
}
