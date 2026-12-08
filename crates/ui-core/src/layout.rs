//! Layout sizes and the pluggable layout engine trait.

pub mod calculation;
pub mod engine;
pub mod flex;
pub(crate) mod geometry;
pub mod grid;
mod placement;
pub(crate) use placement::{overlay_rect, panel_host, preferred_presentation};
pub mod taffy;
pub mod transition;
pub mod virtual_axis;

use crate::foundation::geom::{Insets, Rect};
pub use calculation::Calculation;

/// An inset side that is not declared; the solver derives it.
pub const AUTO: f32 = f32::INFINITY;

/// An author-specified length along one axis.
///
/// `Pct` is relative to the containing block on the same axis; when that is unknown it
/// reads as `Auto`. Percentage heights against an indefinite parent are not errors.
#[derive(Clone, Debug, PartialEq)]
pub enum Len {
    Auto,
    Px(f32),
    Pct(f32),
    Calc(Calculation),
}

impl Len {
    pub fn resolve(&self, basis: Option<f32>) -> Option<f32> {
        match self {
            Self::Auto => None,
            Self::Px(value) => Some(*value),
            Self::Pct(value) => basis
                .filter(|basis| basis.is_finite())
                .map(|basis| basis * (*value / 100.0)),
            Self::Calc(value) => value.resolve(basis),
        }
    }
}

impl From<Calculation> for Len {
    fn from(value: Calculation) -> Self {
        match value.resolve(None) {
            Some(px) => Self::Px(px),
            None => Self::Calc(value),
        }
    }
}

/// How an axis decides its size, independent of context.
#[derive(Clone, Debug, PartialEq)]
pub enum Sizing {
    /// An exact value (CSS `width`), stored as a length so `%` can be expressed.
    Definite(Len),
    /// Shrink to content: `clamp(min_content, avail, max_content)`, CSS fit-content / hug.
    Fit,
    /// Wants the space the parent offers, CSS stretch / fill. The node cannot take it by
    /// itself: a flow parent's cross rule (stretch by default) gives it the cross axis, and
    /// `Grow` shares the main axis. Until something offers space it measures like content,
    /// exactly as `Auto` does — the difference is the declaration, not the computation.
    Stretch,
    /// Decided by the container algorithm (flex main axis, grid item, abspos auto axis).
    Auto,
}

/// The context-free form of one axis: how it sizes, plus explicit bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct AxisSizes {
    pub size: Sizing,
    /// Starts at 0, like CSS `min-width: 0`.
    pub min: Len,
    /// Whether `min` came from a declared bound rather than the default floor.
    pub min_stated: bool,
    /// Starts unbounded, like CSS `max-width: none`.
    pub max: Len,
}

/// A node's size preference along one axis, in the shape of Qt's
/// `(min, sizeHint, max, expanding)` tuple; `sizes()` translates it to [`AxisSizes`].
#[derive(Clone, Debug, PartialEq)]
pub struct AxisSize {
    /// Below this the content breaks (e.g. text would be truncated).
    pub min: Len,
    /// Whether `min` was declared rather than defaulted; a declared zero disables the
    /// automatic content floor, an undeclared zero leaves it in place.
    pub min_stated: bool,
    /// Comfortable size; "hug content" reports the measured extent here.
    pub hint: f32,
    /// Above this a node gains nothing; "fixed" sets min == hint == max.
    pub max: Len,
    /// Which constructor made this value; the numbers alone cannot tell hug from fill.
    pub sizing: Sizing,
}

impl AxisSize {
    /// No preferred size: the container decides this axis.
    pub const fn auto() -> Self {
        Self {
            min: Len::Px(0.0),
            min_stated: false,
            hint: 0.0,
            max: Len::Auto,
            sizing: Sizing::Auto,
        }
    }

    /// A definite preferred size. An unresolved percentage has no hint, so the
    /// engine-only passes treat it as zero while Taffy resolves the percentage.
    pub const fn sized(len: Len) -> Self {
        let hint = match len {
            Len::Px(value) => value,
            _ => 0.0,
        };
        Self {
            min: Len::Px(0.0),
            min_stated: false,
            hint,
            max: Len::Auto,
            sizing: Sizing::Definite(len),
        }
    }

    /// A fixed size: min == hint == max.
    pub const fn fixed(v: f32) -> Self {
        Self {
            min: Len::Px(v),
            min_stated: false,
            hint: v,
            max: Len::Px(v),
            sizing: Sizing::Definite(Len::Px(v)),
        }
    }

    /// Hug content: a lower bound plus the measured extent.
    pub const fn hug(min: f32, hint: f32) -> Self {
        Self {
            min: Len::Px(min),
            min_stated: false,
            hint,
            max: Len::Auto,
            sizing: Sizing::Fit,
        }
    }

    /// Hug content, pinned to `v` for now: still the hug sizing a parent reads, but the
    /// axis' own extent is clamped to `v`. The engine writes this while a size transition
    /// walks a hug axis, so the node never snaps back to its measured extent mid-leg.
    pub const fn hug_pinned(v: f32) -> Self {
        Self {
            min: Len::Px(v),
            min_stated: false,
            hint: v,
            max: Len::Px(v),
            sizing: Sizing::Fit,
        }
    }

    /// Filling: measured like [`hug`](Self::hug), and filled by the parent's cross-axis
    /// rule or by `Grow` on the main axis; a hint stays a basis, never a cap.
    pub const fn fill(min: f32, hint: f32) -> Self {
        Self {
            min: Len::Px(min),
            min_stated: false,
            hint,
            max: Len::Auto,
            sizing: Sizing::Stretch,
        }
    }

    /// Translate to the context-free vocabulary. `hint` is a comfort ceiling only where the
    /// author asked to fit content; a `fill` wants the space itself, so its hint stays a basis.
    pub fn sizes(&self) -> AxisSizes {
        let min_hint = match self.min {
            Len::Px(value) => value,
            _ => 0.0,
        };
        let capped = self.sizing == Sizing::Fit && self.hint.is_finite() && self.hint > min_hint;
        let max = if capped {
            Len::Px(self.hint)
        } else {
            self.max.clone()
        };
        AxisSizes {
            size: self.sizing.clone(),
            min: self.min.clone(),
            min_stated: self.min_stated,
            max,
        }
    }

    pub fn clamp_to(self, lo: f32, hi: f32) -> Self {
        let clamp = |len: Len| match len {
            Len::Px(value) => Len::Px(value.clamp(lo, hi)),
            other => other,
        };
        Self {
            min: clamp(self.min),
            min_stated: self.min_stated,
            hint: self.hint.clamp(lo, hi),
            max: clamp(self.max),
            sizing: self.sizing,
        }
    }
}

impl From<AxisSize> for AxisSizes {
    fn from(axis: AxisSize) -> Self {
        axis.sizes()
    }
}

/// How a node takes spare space on an axis. Covers "fill parent" and "flex weight".
///
/// Weights are continuous, so a flex-grow transition interpolates the factor rather
/// than stepping through an integer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Grow {
    /// Never grows beyond `hint`, yet still shrinks like every item (a declared floor stops it).
    #[default]
    No,
    /// Takes all spare space (when it is the only grower) or shares equally.
    Yes,
    /// Takes spare space proportional to weight.
    Flex(f32),
    /// Grows from a zero basis, so equal weights give equal sizes whatever the content is
    /// (CSS `flex: 1 1 0`); `Yes` and `Flex` grow *on top of* the content instead.
    Split(f32),
}

/// Per-axis layout demand of one node.
#[derive(Clone, Debug, PartialEq)]
pub struct SizeClass {
    pub width: AxisSize,
    pub height: AxisSize,
    pub grow_x: Grow,
    pub grow_y: Grow,
}

impl SizeClass {
    pub const fn fixed(w: f32, h: f32) -> Self {
        Self {
            width: AxisSize::fixed(w),
            height: AxisSize::fixed(h),
            grow_x: Grow::No,
            grow_y: Grow::No,
        }
    }

    pub const fn hug(w: f32, h: f32) -> Self {
        Self {
            width: AxisSize::hug(0.0, w),
            height: AxisSize::hug(0.0, h),
            grow_x: Grow::No,
            grow_y: Grow::No,
        }
    }

    /// Both axes in the context-free vocabulary, leaving the declared fields untouched.
    pub fn axes(&self) -> (AxisSizes, AxisSizes) {
        (self.width.sizes(), self.height.sizes())
    }
}

/// How one grid item sits inside the cell it was given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    /// Fill the cell, or the line in a flow; a definite declared size still wins.
    #[default]
    Stretch,
    Start,
    Center,
    End,
}

/// How a flow or grid container distributes spare space along its main axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JustifyContent {
    /// The layout mode's default: flex-start for flex, stretch for grid.
    #[default]
    Normal,
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// Positioning scheme; `Sticky` is not modelled yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    /// Takes its slot in the flow; insets are ignored.
    #[default]
    Static,
    /// Keeps its slot, and shifts paint and hit by the insets.
    Relative,
    /// Leaves the flow; placed against its containing block.
    Absolute,
    /// Like `Absolute`, but the containing block is always the root box.
    Fixed,
}

/// Placement insets in author lengths, so `left: 50%` means half the containing block.
///
/// CSS resolves `left`/`right` against the containing block's width and `top`/`bottom`
/// against its height; [`resolve`](Self::resolve) does the same.
#[derive(Clone, Debug, PartialEq)]
pub struct LenInsets {
    pub left: Len,
    pub top: Len,
    pub right: Len,
    pub bottom: Len,
}

impl LenInsets {
    /// No side declared.
    pub const AUTO: Self = Self {
        left: Len::Auto,
        top: Len::Auto,
        right: Len::Auto,
        bottom: Len::Auto,
    };

    /// Every side zero.
    pub const ZERO: Self = Self::all(0.0);

    /// Every side the same pixel length.
    pub const fn all(px: f32) -> Self {
        Self::new(Len::Px(px), Len::Px(px), Len::Px(px), Len::Px(px))
    }

    pub const fn new(left: Len, top: Len, right: Len, bottom: Len) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Resolve against a containing block size; an automatic or unresolvable edge is
    pub fn resolve(&self, cb: crate::foundation::geom::Size) -> Insets {
        fn one(len: &Len, avail: f32) -> f32 {
            len.resolve(Some(avail)).unwrap_or(AUTO)
        }
        Insets::new(
            one(&self.left, cb.w),
            one(&self.top, cb.h),
            one(&self.right, cb.w),
            one(&self.bottom, cb.h),
        )
    }

    /// Resolve as a margin or padding edge.
    ///
    /// CSS resolves every percentage edge, including top and bottom, against the
    /// containing block's **width**, not its height. An undeclared edge stays [`AUTO`]
    /// so a margin can still centre; callers that cannot carry an automatic edge use
    /// [`resolve_width_or_zero`](Self::resolve_width_or_zero).
    pub fn resolve_width(&self, cb_width: f32) -> Insets {
        fn one(len: &Len, avail: f32) -> f32 {
            match len {
                Len::Auto => AUTO,
                _ => len.resolve(Some(avail)).unwrap_or(0.0),
            }
        }
        Insets::new(
            one(&self.left, cb_width),
            one(&self.top, cb_width),
            one(&self.right, cb_width),
            one(&self.bottom, cb_width),
        )
    }

    /// Resolve a padding edge, where `auto` is not a legal value and reads as zero.
    pub fn resolve_width_or_zero(&self, cb_width: f32) -> Insets {
        fn one(len: &Len, avail: f32) -> f32 {
            len.resolve(Some(avail)).unwrap_or(0.0)
        }
        Insets::new(
            one(&self.left, cb_width),
            one(&self.top, cb_width),
            one(&self.right, cb_width),
            one(&self.bottom, cb_width),
        )
    }

    /// Grow the vertical edges by `px`.
    ///
    /// Optical line-box adjustments add pixels to a token's padding. A percentage edge
    /// cannot absorb a pixel offset without `calc()`, which the subset does not carry, so
    /// it keeps its declared value; every call site starts from pixel tokens.
    pub fn grow_vertical_px(&mut self, px: f32) {
        fn grow(len: &mut Len, px: f32) {
            if let Len::Px(value) = len {
                *value += px;
            }
        }
        grow(&mut self.top, px);
        grow(&mut self.bottom, px);
    }
}

impl Default for LenInsets {
    fn default() -> Self {
        Self::ZERO
    }
}

impl From<Insets> for LenInsets {
    /// A pixel inset keeps its numbers; an [`AUTO`] side stays undeclared.
    fn from(inset: Insets) -> Self {
        fn one(v: f32) -> Len {
            if v.is_finite() { Len::Px(v) } else { Len::Auto }
        }
        Self::new(
            one(inset.left),
            one(inset.top),
            one(inset.right),
            one(inset.bottom),
        )
    }
}

impl From<f32> for LenInsets {
    fn from(px: f32) -> Self {
        Self::all(px)
    }
}

impl From<(f32, f32)> for LenInsets {
    /// Vertical, horizontal.
    fn from((vertical, horizontal): (f32, f32)) -> Self {
        Self::new(
            Len::Px(horizontal),
            Len::Px(vertical),
            Len::Px(horizontal),
            Len::Px(vertical),
        )
    }
}

impl From<(f32, f32, f32)> for LenInsets {
    /// Top, horizontal, bottom.
    fn from((top, horizontal, bottom): (f32, f32, f32)) -> Self {
        Self::new(
            Len::Px(horizontal),
            Len::Px(top),
            Len::Px(horizontal),
            Len::Px(bottom),
        )
    }
}

impl From<(f32, f32, f32, f32)> for LenInsets {
    /// Top, right, bottom, left.
    fn from((top, right, bottom, left): (f32, f32, f32, f32)) -> Self {
        Self::new(Len::Px(left), Len::Px(top), Len::Px(right), Len::Px(bottom))
    }
}

/// How a node arranges its children.
///
/// This is a layout fact, not a content kind: text, glyph lists and images are
/// content implementations on a `Box` flow, not `Flow` variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flow {
    /// Horizontal flow.
    Row,
    /// Vertical flow.
    Column,
    /// Children stacked on top of each other.
    Stack,
    /// Absolutely positioned relative to the parent.
    Overlay,
    /// Leaf with no flow of its own.
    Box,
    /// Two-dimensional track layout.
    Grid,
}

impl Flow {
    /// A row or a column: the flows that have a main axis and a line.
    pub const fn is_linear(self) -> bool {
        matches!(self, Self::Row | Self::Column)
    }
}

/// Where a node sits: its scheme, insets and stacking order.
///
/// An inset side of [`Len::Auto`] is not declared, so the solver derives it from the
/// opposite side or from the static position.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub position: Position,
    pub inset: LenInsets,
    /// Only a positioned node has an effective `z`; static children use 0.
    pub z: i32,
    /// Set for an anchored overlay; the engine then places it from its anchor instead of
    /// from insets, and lets it escape every clipping ancestor.
    pub overlay: Option<OverlayPlacement>,
    /// Painted at the top layer and free of ancestor clips, but still holding its layout slot.
    pub lift: bool,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            position: Position::Static,
            inset: LenInsets::AUTO,
            z: 0,
            overlay: None,
            lift: false,
        }
    }
}

/// When a row stops being a row: it stacks along its cross axis instead.
///
/// The decision is made while measuring, from the children's own sizes, so the container
/// still lays out in one pass. A stacked child reads its alternate margin, if it declared one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisSwitch {
    /// Stack once a child is taller than this, cross margin included: a line that already
    /// wrapped has broken the row, even if its wrapped width still fits.
    pub max_cross: Option<f32>,
}

/// What an overlay hangs from: a node's box, or a point in the root's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Node(crate::Id),
    Point(crate::foundation::geom::Point),
}

/// Which edge of the anchor the panel unfolds from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Below,
    Above,
    Left,
    Right,
}

/// How the panel lines up with the anchor along the other axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayAlign {
    Start,
    Center,
    End,
}

/// Where a viewport-anchored panel sits inside the window's logical viewport.
///
/// The pair is independent of a [`Side`]: a viewport panel has no element to unfold
/// from, so both axes are stated directly. [`CENTER`](Self::CENTER) is the modal-dialog
/// shape; `{ x: Center, y: End }` is the bottom sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportAnchor {
    pub x: OverlayAlign,
    pub y: OverlayAlign,
}

impl ViewportAnchor {
    pub const CENTER: Self = Self {
        x: OverlayAlign::Center,
        y: OverlayAlign::Center,
    };
    pub const TOP: Self = Self {
        x: OverlayAlign::Center,
        y: OverlayAlign::Start,
    };
    pub const BOTTOM: Self = Self {
        x: OverlayAlign::Center,
        y: OverlayAlign::End,
    };
}

/// Which surface paints the panel an overlay declares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Presentation {
    /// Prefer the parent surface. Descendants of host-managed panels prefer Platform.
    #[default]
    Parent,
    /// Prefer a surface of the platform's own: measured here as content and placed against the
    /// output the tree was given, because the surface must stand where the tree says.
    Platform,
    /// Prefer a window of the platform's own rather than a popup: it carries its own frame, takes
    /// the keyboard like any window, and stands until the app stops declaring it. The rect
    /// is the panel's measured size, not a place the platform must hold it at.
    Window,
}

/// An anchored overlay: where it unfolds from, how far off, and what to do at an edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayPlacement {
    pub anchor: Anchor,
    pub side: Side,
    pub align: OverlayAlign,
    /// Gap between the anchor and the panel.
    pub offset: f32,
    /// Flip to the opposite side when the panel would leave the viewport.
    pub flip: bool,
    /// Panel width follows the anchor's (menus, combo boxes).
    pub match_anchor_width: bool,
    /// Panel height follows the anchor's (drawers, side panes that span their host).
    pub match_anchor_height: bool,
    /// The narrowest the panel may become when it matches the anchor (WinUI's
    /// `ComboBoxPopupThemeMinWidth`): a short trigger still gets a usable panel.
    pub min_width: f32,
    /// Painted by its parent, or presented by the platform.
    pub presentation: Presentation,
}

/// What an anchored placement may do when the panel does not fit its bounds.
///
/// The set is `xdg_positioner`'s, and the tree and the backends apply one rule: a surface
/// that stood anywhere else would map the input its grab routes back into the tree wrongly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    /// Mirror to the anchor's other side.
    pub flip_along: bool,
    /// Mirror to the anchor's other end along the cross axis.
    pub flip_across: bool,
    pub slide_x: bool,
    pub slide_y: bool,
}

impl Fit {
    /// Leave the request alone; the bounds' edge cuts the panel.
    pub const NONE: Self = Self {
        flip_along: false,
        flip_across: false,
        slide_x: false,
        slide_y: false,
    };

    /// Flip first, then slide. No resize: the size is the layout result.
    pub const FLIP_AND_SLIDE: Self = Self {
        flip_along: true,
        flip_across: true,
        slide_x: true,
        slide_y: true,
    };
}

/// Where an anchored panel lands: the preferred placement, adjusted against `bounds`.
///
/// `bounds` is the space the panel must stay inside, in the anchor's own coordinates: the
/// layout gives it the surface's output, and a backend that has no positioner of its own
/// would give it the monitor's work area instead.
pub fn place_anchored(
    anchor: Rect,
    size: crate::foundation::geom::Size,
    side: Side,
    align: OverlayAlign,
    offset: f32,
    fit: Fit,
    bounds: Rect,
) -> Rect {
    let vertical = matches!(side, Side::Below | Side::Above);
    let mut side = side;
    let mut rect = preferred(anchor, size, side, align, offset);

    // Flipping along the unfolding axis changes which side of the anchor the panel is on.
    if fit.flip_along && !fits(rect, bounds, vertical) {
        let flipped = opposite(side);
        let alternative = preferred(anchor, size, flipped, align, offset);
        if overflow(alternative, bounds, vertical) < overflow(rect, bounds, vertical) {
            side = flipped;
            rect = alternative;
        }
    }
    // The cross axis has no other side, only the anchor's other end.
    if fit.flip_across
        && !fits(rect, bounds, !vertical)
        && let Some(align) = flipped_align(align)
    {
        let alternative = preferred(anchor, size, side, align, offset);
        if overflow(alternative, bounds, !vertical) < overflow(rect, bounds, !vertical) {
            rect = alternative;
        }
    }
    if fit.slide_x {
        rect.origin.x = slide(rect.origin.x, rect.size.w, bounds.min_x(), bounds.max_x());
    }
    if fit.slide_y {
        rect.origin.y = slide(rect.origin.y, rect.size.h, bounds.min_y(), bounds.max_y());
    }
    rect
}

/// Place a panel against the viewport itself, for a surface with no element anchor.
///
/// The panel is first aligned inside the viewport on both axes, then slid back inside
/// when `fit` allows it. A panel larger than the viewport lands at the viewport's origin.
pub fn place_in_viewport(
    viewport: Rect,
    size: crate::foundation::geom::Size,
    anchor: ViewportAnchor,
    inset: f32,
    fit: Fit,
) -> Rect {
    let inset = inset.max(0.0);
    let left = viewport.min_x() + inset;
    let top = viewport.min_y() + inset;
    let width = (viewport.size.w - inset * 2.0).max(0.0);
    let height = (viewport.size.h - inset * 2.0).max(0.0);
    let x = along(left, width, size.w, anchor.x);
    let y = along(top, height, size.h, anchor.y);
    let mut rect = Rect::from_origin_size(crate::foundation::geom::Point::new(x, y), size);
    if fit.slide_x {
        rect.origin.x = slide(rect.origin.x, rect.size.w, left, left + width);
    }
    if fit.slide_y {
        rect.origin.y = slide(rect.origin.y, rect.size.h, top, top + height);
    }
    rect
}

/// The placement the side, alignment and offset ask for, before any adjustment.
fn preferred(
    anchor: Rect,
    size: crate::foundation::geom::Size,
    side: Side,
    align: OverlayAlign,
    offset: f32,
) -> Rect {
    let (x, y) = match side {
        Side::Below => (
            along(anchor.min_x(), anchor.size.w, size.w, align),
            anchor.max_y() + offset,
        ),
        Side::Above => (
            along(anchor.min_x(), anchor.size.w, size.w, align),
            anchor.min_y() - offset - size.h,
        ),
        Side::Right => (
            anchor.max_x() + offset,
            along(anchor.min_y(), anchor.size.h, size.h, align),
        ),
        Side::Left => (
            anchor.min_x() - offset - size.w,
            along(anchor.min_y(), anchor.size.h, size.h, align),
        ),
    };
    Rect::from_origin_size(crate::foundation::geom::Point::new(x, y), size)
}

fn along(start: f32, span: f32, length: f32, align: OverlayAlign) -> f32 {
    match align {
        OverlayAlign::Start => start,
        OverlayAlign::Center => start + (span - length) * 0.5,
        OverlayAlign::End => start + span - length,
    }
}

fn opposite(side: Side) -> Side {
    match side {
        Side::Below => Side::Above,
        Side::Above => Side::Below,
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    }
}

/// A centered panel has no other end to move to; only sliding can help it.
fn flipped_align(align: OverlayAlign) -> Option<OverlayAlign> {
    match align {
        OverlayAlign::Start => Some(OverlayAlign::End),
        OverlayAlign::End => Some(OverlayAlign::Start),
        OverlayAlign::Center => None,
    }
}

fn fits(rect: Rect, bounds: Rect, vertical: bool) -> bool {
    let (start, end) = axis(rect, vertical);
    let (low, high) = axis(bounds, vertical);
    start >= low && end <= high
}

fn overflow(rect: Rect, bounds: Rect, vertical: bool) -> f32 {
    let (start, end) = axis(rect, vertical);
    let (low, high) = axis(bounds, vertical);
    (low - start).max(0.0) + (end - high).max(0.0)
}

fn axis(rect: Rect, vertical: bool) -> (f32, f32) {
    if vertical {
        (rect.min_y(), rect.max_y())
    } else {
        (rect.min_x(), rect.max_x())
    }
}

/// Move `value` the least distance that puts `length` inside `low..=high`.
fn slide(value: f32, length: f32, low: f32, high: f32) -> f32 {
    if length >= high - low {
        low
    } else {
        value.clamp(low, high - length)
    }
}

/// A panel the layout pass measured for a surface of the platform's own.
///
/// The rect is where the surface must stand: it was placed against the output the tree was
/// given, so a platform that routes the surface's input back into the tree shifts every
/// position by that same origin. A platform that moved it would leave the two disagreeing.
#[derive(Clone, Debug, PartialEq)]
pub struct PlatformPanel {
    /// The panel subtree's root, laid out in the parent tree.
    pub node: crate::foundation::id::NodeId,
    /// The anchor's rect, in the parent presentation's coordinates.
    pub anchor: Rect,
    /// The panel's own rect in those same coordinates, before any platform adjustment.
    pub rect: Rect,
    pub side: Side,
    pub align: OverlayAlign,
    pub offset: f32,
    /// Whether the surface is a window rather than a popup.
    pub window: bool,
    /// Whether the popup may request an input grab; passive descriptions never do.
    pub interactive: bool,
    /// Permit the compositor to resize and return geometry for content reflow.
    pub constrain_to_bounds: bool,
    /// Whether the window is modal over the surface that opened it.
    pub modal: bool,
    /// The title a window surface carries; a popup never uses it.
    pub title: Option<String>,
}

impl OverlayPlacement {
    /// A panel under `anchor`, left-aligned, no gap: the common menu shape.
    pub fn below(anchor: Anchor) -> Self {
        Self {
            anchor,
            side: Side::Below,
            align: OverlayAlign::Start,
            offset: 0.0,
            flip: true,
            match_anchor_width: false,
            match_anchor_height: false,
            min_width: 0.0,
            presentation: Presentation::Parent,
        }
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    pub fn align(mut self, align: OverlayAlign) -> Self {
        self.align = align;
        self
    }

    pub fn offset(mut self, offset: f32) -> Self {
        self.offset = offset;
        self
    }

    pub fn match_anchor_width(mut self, on: bool) -> Self {
        self.match_anchor_width = on;
        self
    }

    pub fn flip(mut self, on: bool) -> Self {
        self.flip = on;
        self
    }

    pub fn match_anchor_height(mut self, on: bool) -> Self {
        self.match_anchor_height = on;
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Prefer a presentation, subject to host capability and surface inheritance.
    pub fn prefer_presentation(mut self, presentation: Presentation) -> Self {
        self.presentation = presentation;
        self
    }

    /// Compatibility spelling for [`Self::prefer_presentation`].
    pub fn presentation(self, presentation: Presentation) -> Self {
        self.prefer_presentation(presentation)
    }
}

/// One grid track template.
#[derive(Clone, Debug, PartialEq)]
pub enum Track {
    /// Exact logical units.
    Fixed(f32),
    /// The largest max-content of the items on this track.
    Auto,
    /// Share of what fixed and auto tracks leave over.
    Fr(f32),
    /// Content contribution clamped into `[min, max]`; `Auto` defers to the content and
    /// an `Fr` upper bound takes a share of the space the other tracks leave over.
    MinMax(TrackBound, TrackBound),
    /// The largest min-content of the items on this track.
    MinContent,
    /// The largest max-content of the items on this track.
    MaxContent,
    /// A group of tracks repeated; an auto repeat counts how many groups fit the space.
    Repeat(Repeat, Vec<Track>),
}

/// One bound of a `minmax()` track: a length or a share of the free space.
///
/// A separate type because `Len` also sizes boxes and insets, where `fr` means nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum TrackBound {
    Len(Len),
    Fr(f32),
}

/// How many times a `Track::Repeat` repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    /// A fixed count.
    Count(u16),
    /// As many as fit the space, keeping the empty ones.
    AutoFill,
    /// Like `AutoFill`, then the tracks no item landed in collapse.
    AutoFit,
}

/// How items without a `grid_area` take free cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoFlow {
    /// Fill row by row, left to right.
    #[default]
    Row,
    /// Fill column by column, top to bottom.
    Column,
    /// Row flow that backfills the first free cell instead of moving on.
    RowDense,
    /// Column flow that backfills the first free cell instead of moving on.
    ColumnDense,
}

impl AutoFlow {
    /// Whether the primary axis is the row axis.
    pub fn rows_first(self) -> bool {
        matches!(self, AutoFlow::Row | AutoFlow::RowDense)
    }

    /// Whether an item scans from the grid origin instead of the cursor.
    pub fn dense(self) -> bool {
        matches!(self, AutoFlow::RowDense | AutoFlow::ColumnDense)
    }
}

/// A grid container's track template.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackList {
    pub cols: Vec<Track>,
    pub rows: Vec<Track>,
    pub auto_flow: AutoFlow,
}

/// Where an item sits in its parent grid: 0-based row and column plus spans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridArea {
    pub row: u32,
    pub col: u32,
    pub row_span: u32,
    pub col_span: u32,
}

/// Which box a declared dimension measures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BoxSizing {
    #[default]
    ContentBox,
    BorderBox,
}

/// Box edges a node declares around its content.
///
/// `sizing` selects the dimension's reference box; the default is content-box.
/// `border` is an absolute width (CSS does not accept a percentage border) and is
/// separate from the stroke a shape paints, so a node can reserve layout border space
/// without drawing one. Padding and margin carry [`Len`]s so a percentage resolves
/// against the containing block's width once layout knows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoxModel {
    pub sizing: BoxSizing,
    /// Outside the border box; may be negative. Only shifts placement.
    pub margin: LenInsets,
    /// The margin a flow parent uses when it stacked along its cross axis instead.
    pub margin_alt: Option<LenInsets>,
    pub padding: LenInsets,
    /// Inside the border box and outside the padding box. Reserves layout space.
    pub border: crate::foundation::geom::Insets,
}

impl BoxModel {
    /// Everything between the border box and the content box, resolved for a
    /// containing block `cb_width` wide.
    ///
    /// Layout stores the result on the node, so paint, hit testing and content
    /// placement read the same used values instead of resolving twice.
    pub fn inset(&self, cb_width: f32) -> crate::foundation::geom::Insets {
        let (p, b) = (self.padding.resolve_width_or_zero(cb_width), self.border);
        crate::foundation::geom::Insets {
            left: p.left + b.left,
            top: p.top + b.top,
            right: p.right + b.right,
            bottom: p.bottom + b.bottom,
        }
    }

    /// The margin these edges resolve to for a containing block `cb_width` wide.
    pub fn resolved_margin(&self, cb_width: f32) -> crate::foundation::geom::Insets {
        self.margin.resolve_width(cb_width)
    }
}

/// What one container does with content that does not fit its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overflow {
    /// Content paints outside the box; this container contributes no clip.
    #[default]
    Visible,
    /// Content is cut at the box. The box is not a scroll container, so its
    /// automatic minimum size stays content-based.
    Clip,
    /// Content is cut at the box.
    Hidden,
    /// Like `Hidden`, and the wheel may move the content inside the box.
    Scroll,
}

impl Overflow {
    pub const fn is_scroll_container(self) -> bool {
        matches!(self, Self::Hidden | Self::Scroll)
    }
}

/// Per-axis overflow policy of one container; clipping is opt-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clip {
    pub x: Overflow,
    pub y: Overflow,
}

impl Clip {
    pub const VISIBLE: Self = Self {
        x: Overflow::Visible,
        y: Overflow::Visible,
    };

    /// Whether either axis cuts content.
    pub fn clips(self) -> bool {
        self.x != Overflow::Visible || self.y != Overflow::Visible
    }

    /// Whether the wheel may move this container's content.
    pub fn scrolls(self) -> bool {
        self.x == Overflow::Scroll || self.y == Overflow::Scroll
    }

    /// Whether either axis accepts programmatic scrolling, including hidden overflow.
    pub fn is_scroll_container(self) -> bool {
        self.x.is_scroll_container() || self.y.is_scroll_container()
    }
}

/// Constraints handed down by a parent: `min` is a hard lower bound and `max` is the
/// offered space; content larger than `max` overflows instead of shrinking below `min`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Constraints {
    pub min: crate::foundation::geom::Size,
    pub max: crate::foundation::geom::Size,
}

impl Constraints {
    /// Exactly `size`: `min == max == size`.
    pub const fn tight(size: crate::foundation::geom::Size) -> Self {
        Self {
            min: size,
            max: size,
        }
    }

    /// At most `max`: the floor is zero, so any smaller size is allowed.
    pub const fn loose(max: crate::foundation::geom::Size) -> Self {
        Self {
            min: crate::foundation::geom::Size::ZERO,
            max,
        }
    }
}

/// What one measurement call reports: the used size plus its intrinsic contributions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeasureResult {
    pub size: crate::foundation::geom::Size,
    /// The narrowest the node can get without breaking its content.
    pub min_content: crate::foundation::geom::Size,
    /// The size the node takes when nothing constrains it.
    pub max_content: crate::foundation::geom::Size,
    /// What the content itself measured on each axis, before the axis sizing clamped it;
    /// a `Fit` (hug) axis settles on this clamped by the declared bounds.
    pub content: crate::foundation::geom::Size,
    /// First baseline; 0 until the inline pass reports one (P4).
    pub baseline: f32,
}

/// A node's cached measurement, valid only while its constraints and subtree stay put.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LastMeasure {
    pub constraints: Constraints,
    pub result: MeasureResult,
}

/// Statistics returned by a layout pass, used by tests and diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutStats {
    /// How many nodes were measured this pass.
    pub measured: usize,
    /// How many of them were actually measured instead of served from the cache.
    pub remeasured: usize,
}

/// Pluggable layout engine.
///
/// [`taffy::TaffyLayout`] solves normal and detached content with Taffy.
/// [`engine::BuiltinLayout`] remains available for compatibility and reference use.
pub trait LayoutEngine {
    /// Solve the store's layout, writing each node's geometry.
    fn solve<S: crate::layout::engine::LayoutStore>(
        &mut self,
        tree: &mut S,
        root: NodeIdLocal,
        constraints: Constraints,
    ) -> LayoutStats;

    /// Whether this engine can solve only dirty subtrees.
    fn supports_incremental(&self) -> bool {
        false
    }
}

// Local alias so this module does not force a tree import in doc examples.
pub use crate::foundation::id::NodeId as NodeIdLocal;

/// Helper: the rect a child gets inside a parent's content box.
pub fn place(parent_content: Rect, size: crate::foundation::geom::Size) -> Rect {
    Rect::from_origin_size(parent_content.origin, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hug and fill must no longer be byte-identical: one fits content, one stretches.
    #[test]
    fn hug_and_fill_choose_different_sizing() {
        let hug: AxisSizes = AxisSize::hug(0.0, 0.0).into();
        let fill: AxisSizes = AxisSize::fill(0.0, 0.0).into();
        assert_eq!(hug.size, Sizing::Fit);
        assert_eq!(fill.size, Sizing::Stretch);
        assert_ne!(hug, fill);
    }

    /// A percentage bound cannot be flattened into the hint; it stays a `Len`.
    #[test]
    fn percentage_bounds_survive_the_context_free_form() {
        let axis = AxisSize {
            min: Len::Pct(10.0),
            min_stated: true,
            hint: 0.0,
            max: Len::Pct(90.0),
            sizing: Sizing::Fit,
        };
        let sizes = axis.sizes();
        assert_eq!(sizes.min, Len::Pct(10.0));
        assert_eq!(sizes.max, Len::Pct(90.0));
    }
}
