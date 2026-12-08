//! A retained scroll container.

use ui_core::foundation::geom::{Color, Corners};
use ui_core::input::handlers::{EventCtx, EventKind};
use ui_core::input::scroll::ScrollConfig;
use ui_core::input::scroll::{ScrollBehavior, ScrollToOptions};
use ui_core::layout::{Clip, Len, LenInsets, Overflow};
use ui_core::{
    Component, ComponentInputs, CursorShape, Cx, Id, Identity, Interactive, NodeElement,
    ParentElement, RootAttributes, Sense, Styled, View,
};

/// Which axes this container scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollAxis {
    /// A vertical list or page.
    #[default]
    Vertical,
    /// A horizontal strip.
    Horizontal,
    /// Both axes; the content size decides each.
    Both,
}

impl ScrollAxis {
    const fn clip(self) -> Clip {
        match self {
            Self::Vertical => Clip {
                x: Overflow::Hidden,
                y: Overflow::Scroll,
            },
            Self::Horizontal => Clip {
                x: Overflow::Scroll,
                y: Overflow::Hidden,
            },
            Self::Both => Clip {
                x: Overflow::Scroll,
                y: Overflow::Scroll,
            },
        }
    }

    const fn row(self) -> bool {
        matches!(self, Self::Horizontal)
    }
}

/// One engine-owned scroller.
///
/// The engine stores the offset and routes the wheel; the control only marks the
/// subtree scroll-owned and states which axes may move. A scrollbar is a separate
/// [`Scrollbar`] overlay the caller places inside this container; the scroller
/// itself does not draw one automatically.
#[derive(PartialEq, ui_core::Component)]
pub struct Scroll {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    axis: ScrollAxis,
    config: Option<ScrollConfig>,
}

impl Scroll {
    pub fn vertical() -> Self {
        Self::axis(ScrollAxis::Vertical)
    }

    pub fn horizontal() -> Self {
        Self::axis(ScrollAxis::Horizontal)
    }

    pub fn both() -> Self {
        Self::axis(ScrollAxis::Both)
    }

    pub fn axis(axis: ScrollAxis) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            axis,
            config: None,
        }
    }

    /// Override the inherited wheel smoothing, edge effect or pan policy.
    pub fn config(mut self, config: ScrollConfig) -> Self {
        self.config = Some(config);
        self
    }
}

impl Component for Scroll {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = if self.axis.row() {
            ui_core::div().row()
        } else {
            ui_core::div().column()
        }
        .class("ui-scroll")
        .clip(self.axis.clip())
        .sense(Sense::SCROLL_OWNED);
        if let Some(config) = self.config {
            root = root.scroll_config(config);
        }
        root = root.child(cx.children());
        root
    }
}

/// The visible thumb's length and travel for a viewport and content.
///
/// This is the same sizing rule as GPUI's scrollbar: the thumb is the content's
/// visible fraction, floored to `min`, and it travels the leftover track as the
/// offset travels the content's overflow.
pub fn thumb_geometry(viewport: f32, extent: f32, offset: f32, min: f32) -> (f32, f32) {
    let overflow = (extent - viewport).max(0.0);
    if overflow <= 0.0 {
        // Nothing to scroll: a full-length, pinned thumb would be a lie.
        return (0.0, 0.0);
    }
    let size = (viewport * viewport / extent).max(min);
    let travel = (viewport - size).max(0.0);
    let start = (offset / overflow) * travel;
    (size, start)
}

/// The offset a thumb dragged to `along` asks for.
///
/// `along` is the pointer's position inside the track, `thumb` the thumb's length,
/// `travel` the distance its leading edge can move and `overflow` the content's
/// scrollable extent. The pointer holds the thumb at its centre, so a press anywhere
/// on the track lands the thumb there instead of jumping by a grab offset the control
/// would have to remember across frames.
///
/// This is the inverse of [`thumb_geometry`] for a chosen thumb position, and it is
/// public so a caller that draws its own thumb from that geometry can drag it without
/// duplicating the rule.
pub fn thumb_drag_offset(along: f32, thumb: f32, travel: f32, overflow: f32) -> f32 {
    if !(travel > 0.0) || !(overflow > 0.0) {
        return 0.0;
    }
    let start = (along - thumb * 0.5).clamp(0.0, travel);
    start / travel * overflow
}

/// The viewport a scroller assumes before its first layout.
const UNMEASURED_VIEWPORT: f32 = 800.0;

/// The rows of a long list that a viewport can show, and the space the rest takes.
///
/// A list of ten thousand rows declares ten thousand nodes every frame; a window
/// declares the visible ones between two spacers. The heights given here must be
/// the heights the rows are declared at, or the spacers and the scroll extent
/// disagree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowWindow {
    /// First row in the window.
    pub first: usize,
    /// One past the last row in the window.
    pub last: usize,
    /// Height the rows before the window take.
    pub above: f32,
    /// Height the rows after it take.
    pub below: f32,
}

impl RowWindow {
    /// The rows meeting the scroller's viewport, widened by `overscan` on both sides.
    ///
    /// The scroller's geometry is one frame old, so a fling moves the content under
    /// a window chosen from the offset it had; `overscan` is what hides that. Before
    /// the first layout there is no viewport at all and the window assumes a fixed
    /// fallback viewport.
    pub fn of(
        cx: &ui_core::cx::Cx<'_>,
        scroller: Id,
        count: usize,
        overscan: f32,
        height: impl Fn(usize) -> f32,
    ) -> Self {
        let (offset, viewport) = match cx.scroll_of(scroller) {
            Some(geom) => {
                // A rubber band paints the content past its end for a frame or two; the
                // rows at that end are still the ones on screen, so clamp first.
                let viewport = geom.viewport_h.max(0.0);
                let end = (geom.extent_h - viewport).max(0.0);
                (geom.offset_y.clamp(0.0, end), viewport)
            }
            None => (0.0, UNMEASURED_VIEWPORT),
        };
        let overscan = overscan.max(0.0);
        let top_edge = (offset - overscan).max(0.0);
        let bottom_edge = offset + viewport + overscan;

        // One pass finds the first row whose bottom passes the top edge, and the first
        // row that starts at or past the bottom one; both are `count` when nothing
        // qualifies.
        let mut top = 0.0;
        let mut above = 0.0;
        let mut first = count;
        let mut last = count;
        for row in 0..count {
            let height = height(row).max(0.0);
            if first == count && top + height > top_edge {
                first = row;
                above = top;
            }
            if last == count && top >= bottom_edge {
                last = row;
            }
            top += height;
        }
        let total = top;
        if first == count {
            // No row reaches the viewport: an empty list, or rows of no height.
            return Self {
                first: count,
                last: count,
                above: total,
                below: 0.0,
            };
        }
        let last = last.max(first);
        let mut shown = 0.0;
        for row in first..last {
            shown += height(row).max(0.0);
        }
        Self {
            first,
            last,
            above,
            below: (total - above - shown).max(0.0),
        }
    }
}

/// The heights a list's rows have been measured at, with an estimate standing in
/// for the rows that have never been laid out.
///
/// A row is measured by being declared: its box is read on the following frame, and
/// a row that has been on screen keeps its true height when scrolled back to. Only a
/// row never seen is estimated, so a jump into the middle of a list lands
/// approximately and settles as the rows around it are measured. A width change
/// invalidates every measurement: start a fresh table.
pub struct RowHeights {
    /// The floor for an unmeasured row: a one-line row's height, as the caller
    /// declares it.
    estimate: f32,
    measured: std::collections::HashMap<usize, f32>,
    /// The height unmeasured rows are predicted at: the average of what layout has
    /// given the rows it declared, never below `estimate`.
    predicted: f32,
    measured_sum: f32,
    /// The rows the last window declared; their boxes are what this frame reads.
    last: Option<(usize, usize)>,
}

impl RowHeights {
    /// A table whose unmeasured rows all take `estimate` until layout measures some.
    pub fn new(estimate: f32) -> Self {
        let estimate = if estimate.is_finite() {
            estimate.max(0.0)
        } else {
            0.0
        };
        Self {
            estimate,
            measured: std::collections::HashMap::new(),
            predicted: estimate,
            measured_sum: 0.0,
            last: None,
        }
    }

    /// The height of `row`: what layout gave it, or what the measured rows predict.
    pub fn height(&self, row: usize) -> f32 {
        self.measured.get(&row).copied().unwrap_or(self.predicted)
    }

    /// The rows meeting `scroller`'s viewport, after learning the heights the last
    /// window declared through `row_id`.
    pub fn window(
        &mut self,
        cx: &ui_core::cx::Cx<'_>,
        scroller: Id,
        count: usize,
        overscan: f32,
        row_id: impl Fn(usize) -> Id,
    ) -> RowWindow {
        if let Some((first, last)) = self.last {
            for row in first..last.min(count) {
                let Some(rect) = cx.rect_of(row_id(row)) else {
                    continue;
                };
                let height = rect.size.h;
                if height.is_finite() && height >= 0.0 && self.measured.get(&row) != Some(&height) {
                    if let Some(previous) = self.measured.insert(row, height) {
                        self.measured_sum -= previous;
                    }
                    self.measured_sum += height;
                    let count = self.measured.len() as f32;
                    self.predicted = (self.measured_sum / count).max(self.estimate);
                }
            }
        }
        let window = RowWindow::of(cx, scroller, count, overscan, |row| self.height(row));
        self.last = Some((window.first, window.last));
        window
    }
}

/// When a scrollbar is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollbarVisibility {
    /// Show while the content overflows. The fade-out after wheel activity is not
    /// implemented yet; the bar stays visible while there is something to scroll.
    Auto,
    /// Always drawn, even when the content fits.
    Always,
    /// Never drawn; scrolling stays a wheel-only interaction.
    Never,
}

/// The scrollbar's visual treatment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollbarStyle {
    /// A slim floating thumb over the content.
    Thin,
    /// A sturdier thumb that reserves its own track.
    Solid,
}

impl ScrollbarStyle {
    const fn thickness(self) -> f32 {
        match self {
            Self::Thin => 4.0,
            Self::Solid => 11.0,
        }
    }
}

/// Scrollbar appearance and behaviour.
///
/// The geometry is never stored: the bar reads the engine's scroll state every
/// build, so a wheel, a clamp or a resize places the thumb without a second
/// source of truth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarConf {
    pub visibility: ScrollbarVisibility,
    pub style: ScrollbarStyle,
    /// The shortest a thumb may be, so huge content does not shrink it to a dot.
    pub thumb_min: f32,
    /// The thumb colour.
    pub thumb: Color,
    pub track: Color,
}

impl Default for ScrollbarConf {
    fn default() -> Self {
        Self {
            visibility: ScrollbarVisibility::Auto,
            style: ScrollbarStyle::Thin,
            thumb_min: 25.0,
            thumb: Color::from_rgba8(0, 0, 0, 64),
            track: Color::TRANSPARENT,
        }
    }
}

impl ScrollbarConf {
    pub fn auto() -> Self {
        Self::default()
    }

    pub fn always() -> Self {
        Self {
            visibility: ScrollbarVisibility::Always,
            ..Self::default()
        }
    }

    pub fn never() -> Self {
        Self {
            visibility: ScrollbarVisibility::Never,
            ..Self::default()
        }
    }

    pub fn thumb_min(mut self, min: f32) -> Self {
        self.thumb_min = min;
        self
    }
}

/// One scrollbar overlay for an engine-owned scroller.
///
/// Place the bar beside the scroller — a `stack` holding the scroller and then
/// the bar, marked `relative` — never inside it: a scroll container translates
/// every child by its offset, so an inside bar would scroll away with the
/// content. The bar reads
/// `Cx::scroll_of(scroller)` during the build, which registers the scroll memo,
/// so a wheel that moves the scroller rebuilds the bar with the new thumb.
///
/// A press anywhere on the track starts a drag: the thumb follows the pointer's
/// centre and drives the scroller through [`EventCtx::scroll_to_id`]. The `Auto`
/// fade is not implemented yet, so an `Auto` bar stays visible while the content
/// overflows.
#[derive(PartialEq, ui_core::Component)]
pub struct Scrollbar {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    scroller: Id,
    axis: ScrollAxis,
    conf: ScrollbarConf,
}

impl Scrollbar {
    pub fn vertical(scroller: impl Into<Id>) -> Self {
        Self::new(scroller.into(), ScrollAxis::Vertical)
    }

    pub fn horizontal(scroller: impl Into<Id>) -> Self {
        Self::new(scroller.into(), ScrollAxis::Horizontal)
    }

    fn new(scroller: Id, axis: ScrollAxis) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            scroller,
            axis,
            conf: ScrollbarConf::default(),
        }
    }

    pub fn conf(mut self, conf: ScrollbarConf) -> Self {
        self.conf = conf;
        self
    }
}

impl Component for Scrollbar {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        // The track takes the pointer so a press can start a drag; the thumb itself
        // still passes presses up to the track.
        let mut root = ui_core::div()
            .absolute()
            .class("ui-scrollbar")
            .sense(Sense::HOVER);
        root = if self.axis == ScrollAxis::Horizontal {
            root.class("horizontal")
        } else {
            root.class("vertical")
        };
        if self.conf.visibility == ScrollbarVisibility::Never {
            return root;
        }
        let Some(geom) = cx.scroll_of(self.scroller) else {
            return root;
        };
        let horizontal = self.axis == ScrollAxis::Horizontal;
        let (viewport, extent, offset) = if horizontal {
            (geom.viewport_w, geom.extent_w, geom.offset_x)
        } else {
            (geom.viewport_h, geom.extent_h, geom.offset_y)
        };
        if viewport <= 0.0 || extent <= viewport {
            return root;
        }
        let thickness = self.conf.style.thickness();
        let corners = Corners::all(thickness * 0.5);
        let (size, start) = thumb_geometry(viewport, extent, offset, self.conf.thumb_min);
        let travel = (viewport - size).max(0.0);
        let overflow = (extent - viewport).max(0.0);
        let (bar_inset, bar_width, bar_height) = if horizontal {
            (
                LenInsets {
                    left: Len::Px(0.0),
                    bottom: Len::Px(0.0),
                    ..LenInsets::AUTO
                },
                viewport,
                thickness,
            )
        } else {
            (
                LenInsets {
                    top: Len::Px(0.0),
                    right: Len::Px(0.0),
                    ..LenInsets::AUTO
                },
                thickness,
                viewport,
            )
        };
        let thumb_inset = if horizontal {
            LenInsets {
                left: Len::Px(start),
                bottom: Len::Px(0.0),
                ..LenInsets::AUTO
            }
        } else {
            LenInsets {
                top: Len::Px(start),
                right: Len::Px(0.0),
                ..LenInsets::AUTO
            }
        };
        let (thumb_width, thumb_height) = if horizontal {
            (size, thickness)
        } else {
            (thickness, size)
        };
        let scroller = self.scroller;
        let drag = move |event: &mut EventCtx<'_>| {
            let Some(local) = event.local else {
                return;
            };
            let along = if horizontal { local.x } else { local.y };
            let offset = thumb_drag_offset(along, size, travel, overflow);
            let options = ScrollToOptions {
                x: horizontal.then_some(offset),
                y: (!horizontal).then_some(offset),
                behavior: ScrollBehavior::Instant,
            };
            event.scroll_to_id(scroller, options);
        };
        root = root
            .inset(bar_inset)
            .width(bar_width)
            .height(bar_height)
            .background_color(self.conf.track)
            .border_radius(corners)
            .cursor(CursorShape::Arrow)
            .on(EventKind::DragStarted | EventKind::DragMoved, drag);
        root.child(
            ui_core::div()
                .absolute()
                .class("ui-scrollbar-thumb")
                .sense(Sense::PASS_THROUGH)
                .inset(thumb_inset)
                .width(thumb_width)
                .height(thumb_height)
                .background_color(self.conf.thumb)
                .border_radius(corners),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{thumb_drag_offset, thumb_geometry};

    #[test]
    fn dragging_the_thumb_is_the_inverse_of_placing_it() {
        // A 100-tall viewport over 400 of content: the thumb is a quarter of the
        // track, so a drag to the far end asks for the full 300 overflow.
        let (thumb, start) = thumb_geometry(100.0, 400.0, 0.0, 25.0);
        assert_eq!((thumb, start), (25.0, 0.0));
        let travel = 100.0 - thumb;
        assert_eq!(thumb_drag_offset(0.0, thumb, travel, 300.0), 0.0);
        assert_eq!(thumb_drag_offset(50.0, thumb, travel, 300.0), 150.0);
        assert_eq!(thumb_drag_offset(100.0, thumb, travel, 300.0), 300.0);
        assert_eq!(
            thumb_drag_offset(140.0, thumb, travel, 300.0),
            300.0,
            "a pointer past the track clamps to the end"
        );
        // Placing the thumb at the offset a drag reports returns the same leading edge.
        for along in [0.0, 12.0, 50.0, 73.0, 100.0] {
            let offset = thumb_drag_offset(along, thumb, travel, 300.0);
            let (_, placed) = thumb_geometry(100.0, 400.0, offset, 25.0);
            let expected = (along - thumb * 0.5).clamp(0.0, travel);
            assert!((placed - expected).abs() < 0.001);
        }
    }

    #[test]
    fn a_thumb_with_no_travel_or_overflow_asks_for_no_scroll() {
        assert_eq!(thumb_drag_offset(40.0, 100.0, 0.0, 300.0), 0.0);
        assert_eq!(thumb_drag_offset(40.0, 25.0, 75.0, 0.0), 0.0);
    }
}
