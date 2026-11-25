//! The neutral bridge between the retained tree and a style resolver.
//!
//! `ui-core` owns the element tree and knows when a declaration changes. It does not
//! parse stylesheets or know what `@button` means. A layer above supplies a
//! [`StyleResolver`] that turns one element's facts, routed state and ancestry into
//! values on a [`StyleSink`]; the reconciler lowers that sink over the builder's groups
//! and then applies the inline declaration, so a builder statement wins.

use std::any::Any;
use std::rc::Rc;

use smallvec::SmallVec;

use crate::cursor::CursorShape;
use crate::env::Env;
use crate::geom::{Color, Corners, Insets, Size};
use crate::paint::PaintTransitions;
use crate::signal::SignalStamp;
use crate::view::{StyleFacts, WidgetState};

/// One ancestor of the element being styled, as a descendant selector sees it.
#[derive(Clone)]
pub struct StyleNode {
    /// Selector facts the view declared on this node.
    pub facts: StyleFacts,
    /// Interaction state the engine routed to this node this frame.
    pub state: WidgetState,
}

/// One element's inputs for one resolve.
///
/// The element is stated separately from its ancestry because the last entry of a
/// descendant selector is the element itself, not one of its ancestors.
pub struct StyleInput<'a> {
    /// Selector facts the element's declaration states.
    pub facts: &'a StyleFacts,
    /// The interaction state the engine routed to this element this frame.
    pub state: WidgetState,
    /// The environment captured where this element was declared, for provider values.
    pub env: Option<&'a std::sync::Arc<Env>>,
    /// Ancestors, root first, excluding the element.
    pub ancestry: &'a [StyleNode],
    /// The provider cells this resolve reads. The resolver pushes a stamp for each
    /// value it peeks; the record keeps them, so a later write names its readers.
    pub reads: &'a mut Vec<SignalStamp>,
    pub viewport: Size,
    /// The nearest ancestor's resolved value from this pass, `None` at the root.
    pub parent: Option<&'a Rc<dyn Any>>,
}

/// The values one resolve lowers into an element.
///
/// A setter states only what the sheet resolved; an unset value leaves the builder's
/// group alone. Ink is applied with the content, after the inline declaration has been
/// folded, so its source order is the same as the other properties'.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleSink {
    pub(crate) ink: Option<Color>,
    pub(crate) fill: Option<Color>,
    pub(crate) radius: Option<Corners>,
    pub(crate) opacity: Option<f32>,
    pub(crate) padding: Option<Insets>,
    pub(crate) cursor: Option<CursorShape>,
    pub(crate) pointer_events: Option<bool>,
    pub(crate) transitions: Option<PaintTransitions>,
}

impl StyleSink {
    pub fn ink(&mut self, color: Color) {
        self.ink = Some(color);
    }

    pub fn fill(&mut self, color: Color) {
        self.fill = Some(color);
    }

    pub fn radius(&mut self, corners: Corners) {
        self.radius = Some(corners);
    }

    /// CSS clamps opacity; the engine composites a 0..=1 factor.
    pub fn opacity(&mut self, opacity: f32) {
        self.opacity = Some(opacity.clamp(0.0, 1.0));
    }

    pub fn padding(&mut self, padding: Insets) {
        self.padding = Some(padding);
    }

    pub fn cursor(&mut self, cursor: CursorShape) {
        self.cursor = Some(cursor);
    }

    /// `pointer-events: none` lets the pointer through this element.
    pub fn pointer_events(&mut self, pass_through: bool) {
        self.pointer_events = Some(pass_through);
    }

    pub fn transitions(&mut self, transitions: PaintTransitions) {
        self.transitions = Some(transitions);
    }
}

/// Lower one sink over an element the pass has already reset to the builder's groups.
pub(crate) fn lower(element: &mut crate::element::Element, sink: &StyleSink) {
    if let Some(fill) = sink.fill
        && let crate::draw::Shape::Box { fill: painted, .. } =
            crate::element::box_shape(&mut element.paint.shapes)
    {
        *painted = fill;
    }
    if let Some(corners) = sink.radius
        && let crate::draw::Shape::Box {
            corners: painted, ..
        } = crate::element::box_shape(&mut element.paint.shapes)
    {
        *painted = corners;
    }
    if let Some(opacity) = sink.opacity {
        element.paint.values.opacity = Some(opacity);
    }
    if let Some(padding) = sink.padding {
        element.layout.box_model.padding = padding;
    }
    if let Some(cursor) = sink.cursor {
        element.interaction.cursor = Some(cursor);
    }
    if let Some(pass_through) = sink.pointer_events {
        let bit = crate::sense::Sense::PASS_THROUGH.bits();
        let bits = element.interaction.sense.bits();
        element.interaction.sense = crate::sense::Sense::from_bits(if pass_through {
            bits | bit
        } else {
            bits & !bit
        });
    }
    if let Some(transitions) = sink.transitions {
        element.paint.transitions = transitions;
    }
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
    /// This element's resolved style, which its children read as their parent.
    pub(crate) resolved: Rc<dyn Any>,
    /// The parent snapshot the last resolve read. Identity comparison tells the pass
    /// whether an unchanged element still cascades onto the same inheritance input.
    pub(crate) parent: Option<Rc<dyn Any>>,
    /// The routed state the last resolve read; a difference rematches the subtree.
    pub(crate) state: WidgetState,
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
    /// Facts, stylesheet or structure changed: match the element and its subtree.
    Match,
}
