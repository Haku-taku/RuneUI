//! The old lane's payload behind the content seam.
//!
//! The layout engine no longer matches `NodeData`; this adapter answers for it. It is
//! crate-private and is deleted together with the old lane.

use std::any::Any;

use crate::content::{
    ContentChanges, MeasureCtx, Measured, PaintCtx, PlaceCtx, RuntimeContent as Content, WrapWidth,
    measure_block, place_text_holders, push_math, push_text, resolve_wrap_width, text_hit_behavior,
    text_size_class,
};
use crate::foundation::geom::{Rect, Size};
use crate::foundation::id::NodeId;
use crate::input::hit::HitBehavior;
use crate::input::sense::Sense;
use crate::layout::SizeClass;
use crate::text::formula::Formula;
use crate::tree::NodeData;

impl Content for NodeData {
    fn update(&mut self, new: Box<dyn Content>) -> ContentChanges {
        let Ok(new) = new.into_any().downcast::<NodeData>() else {
            return ContentChanges::all();
        };
        // Equality ignores the lines a previous measure stored, so a real declaration
        // change drops them; the engine measures again and stores fresh ones.
        if *self == *new {
            return ContentChanges::empty();
        }
        *self = *new;
        ContentChanges::all()
    }

    fn measure(&mut self, ctx: &mut MeasureCtx<'_>) -> Measured {
        match self {
            NodeData::Text {
                block,
                nowrap,
                inline,
                wrap_width,
                ..
            } => {
                let (measured, lines, wrap) = measure_block(block, *nowrap, ctx);
                *inline = Some(lines);
                *wrap_width = wrap;
                measured
            }
            NodeData::Math { formula, .. } => measure_math(formula, ctx),
            // A container is flow, not content: the store never hands one over.
            NodeData::Container(_) => Measured::default(),
        }
    }

    fn inline_layout(&self) -> Option<&std::sync::Arc<crate::text::InlineLayout>> {
        match self {
            NodeData::Text { inline, .. } => inline.as_ref(),
            _ => None,
        }
    }

    fn wrap_width(&self) -> Option<WrapWidth> {
        match self {
            NodeData::Text { wrap_width, .. } => Some(*wrap_width),
            _ => None,
        }
    }

    fn paint(&self, ctx: &mut PaintCtx<'_>) {
        match self {
            NodeData::Text {
                block,
                ink,
                caret,
                selection,
                composing,
                wrap_width,
                inline,
                ..
            } => {
                // The engine owns the blink clock; the dark half has no caret.
                let caret = if ctx.blink == Some(false) {
                    None
                } else {
                    *caret
                };
                let wrap = resolve_wrap_width(Some(*wrap_width), ctx.rect.size.w, ctx.padding);
                push_text(
                    ctx,
                    block,
                    *ink,
                    inline.clone(),
                    wrap,
                    caret,
                    selection.clone(),
                    composing.clone(),
                );
            }
            NodeData::Math {
                formula,
                family,
                ink,
            } => push_math(ctx, formula, family, *ink),
            NodeData::Container(_) => {}
        }
    }

    fn size_class(&self, sc: SizeClass) -> SizeClass {
        match self {
            NodeData::Text { .. } => text_size_class(sc),
            _ => sc,
        }
    }

    fn hit_behavior(&self, sense: Sense) -> HitBehavior {
        match self {
            NodeData::Text { .. } => text_hit_behavior(sense),
            _ => HitBehavior::Opaque,
        }
    }

    fn place_holders(&self, ctx: &PlaceCtx<'_>) -> Vec<(NodeId, Rect)> {
        match self {
            NodeData::Text { block, .. } => place_text_holders(block, ctx),
            _ => Vec::new(),
        }
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn state(&self) -> &dyn Any {
        self
    }
}

fn measure_math(formula: &Formula, ctx: &MeasureCtx<'_>) -> Measured {
    // A formula cannot reflow: its width is what it is, so min and max coincide and a
    // narrow parent does not ask it to wrap.
    let pad = ctx.box_model.padding.resolve_width_or_zero(ctx.available.w);
    let content = Size::new(
        formula.width + pad.left + pad.right,
        formula.height() + pad.top + pad.bottom,
    );
    Measured {
        content,
        min: content,
        max: content,
        baseline: pad.top + formula.ascent,
    }
}
