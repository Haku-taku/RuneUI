//! Computed state owned by one retained element.
//!
//! The element's declaration says what it should look like; this state is what
//! the last layout, paint and animation passes computed. It survives a prop
//! update and is dropped with the element when identity remounts.

use std::sync::Arc;

use crate::geom::{Point, Rect, Size};
use crate::paint::{PaintState, PaintStyle};

/// Computed state for one retained element.
///
/// Fields are grouped by the pass that writes them and the pass that reads
/// them, not by property kind: layout owns `layout` and `text`, animation owns
/// `paint`, `presence` and the folded offsets, and paint reads most groups.
pub struct ComputedState {
    /// Geometry and the incremental-layout cache.
    pub layout: LayoutState,
    /// Current and declared paint values plus travelling properties.
    pub paint: PaintState,
    /// Paint-time displacement, own and folded.
    pub offsets: OffsetState,
    /// Enter/exit progress and its group opacity and scale.
    pub presence: PresenceState,
    /// Clipping inherited from the ancestors.
    pub clip: ClipState,
    /// State folded down the declaration path.
    pub inherited: InheritedState,
}

impl Default for ComputedState {
    fn default() -> Self {
        Self {
            layout: LayoutState::default(),
            paint: PaintState::at(PaintStyle::BASE),
            offsets: OffsetState::default(),
            presence: PresenceState::default(),
            clip: ClipState::default(),
            inherited: InheritedState::default(),
        }
    }
}

impl ComputedState {
    /// Displacement applied at paint and hit time, never to layout.
    pub fn paint_offset(&self) -> Point {
        self.offsets.total()
    }

    /// The rect as drawn and hit tested.
    pub fn visual_rect(&self) -> Rect {
        self.layout.border_box.translate(self.paint_offset())
    }
}

/// The layout pass's result and its cache.
pub struct LayoutState {
    /// Border box from the last layout pass. Declared sizes are border-box
    /// sizes, so padding and border paint inside this rect.
    pub border_box: Rect,
    /// Narrowest and preferred sizes the content allows.
    pub intrinsic: IntrinsicSize,
    /// Content extent inside a scroller; `None` until a placement measures it.
    pub scroll_extent: Option<Size>,
    /// The flow stacked along its cross axis because it no longer fit.
    pub cross_stacked: bool,
    /// This subtree needs another layout pass.
    pub dirty: bool,
    /// Last measurement, reusable while the constraints repeat.
    pub last_measure: Option<crate::layout::LastMeasure>,
    /// Position among siblings, which is also paint order.
    pub sibling_order: u32,
    /// The box the node last occupied, for a kept or collapsed exit slot.
    pub exit_size: Size,
    /// First baseline from the node's top edge.
    pub baseline: f32,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            border_box: Rect::ZERO,
            intrinsic: IntrinsicSize::default(),
            scroll_extent: None,
            cross_stacked: false,
            dirty: true,
            last_measure: None,
            sibling_order: 0,
            exit_size: Size::ZERO,
            baseline: 0.0,
        }
    }
}

/// The range the content measures between.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IntrinsicSize {
    /// Narrowest size the content allows.
    pub min: Size,
    /// Size the content wants when unconstrained.
    pub max: Size,
}

/// Paint-time displacement in the node's own and folded forms.
///
/// The declared part is folded afresh from `local` each pass, never by adding
/// to `folded`, so a skipped subtree cannot compound its ancestors' movement.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OffsetState {
    /// This declaration's own visual displacement.
    pub local: Point,
    /// Declared displacement folded through the ancestors.
    pub folded: Point,
    /// Enter/exit displacement folded through the ancestors.
    pub presence: Point,
    /// Animated translate still owed over the declared one, folded through
    /// the ancestors.
    pub owed: Point,
}

impl OffsetState {
    /// Everything paint and hit testing add to the laid-out rect.
    pub fn total(&self) -> Point {
        self.folded + self.presence + self.owed
    }
}

/// An entering or leaving node's progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresenceState {
    /// 0 at the enter start, 1 once settled.
    pub progress: f32,
    /// Group opacity while entering.
    pub alpha: f32,
    /// Painted scale about the node's centre.
    pub scale: f32,
    /// This node's own enter/exit displacement, before folding.
    pub shift: Point,
}

impl Default for PresenceState {
    fn default() -> Self {
        Self {
            progress: 1.0,
            alpha: 1.0,
            scale: 1.0,
            shift: Point::ZERO,
        }
    }
}

/// Clipping inherited from ancestors.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClipState {
    /// The final clip rectangle.
    pub mask: Rect,
    /// The same clip with scroll viewports left out.
    pub focus: Rect,
}

/// State folded down the declaration path.
#[derive(Clone, Debug, Default)]
pub struct InheritedState {
    /// Inert, folded from this node and every ancestor.
    pub disabled: bool,
    /// Environment in force at this node.
    pub env: Option<Arc<crate::env::Env>>,
}
