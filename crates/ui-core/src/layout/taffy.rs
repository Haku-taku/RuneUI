//! Taffy-backed layout.
//!
//! Taffy owns the CSS box model, flex and grid algorithms. This module only translates
//! the engine's declarations into Taffy styles, measures content leaves, and writes the
//! result back into the store. Engine-only concepts (anchored overlays, platform panels,
//! scroll correction) stay outside the translation and run after the solve.

use taffy::geometry::{Line as TLine, Point as TPoint, Rect as TRect, Size as TSize};
use taffy::prelude::{
    AlignItems, AvailableSpace, BoxSizing, Dimension, Display, FlexDirection, FromFr, FromLength,
    FromPercent, GridAutoFlow, GridPlacement, GridTemplateComponent, JustifyContent,
    LengthPercentage, LengthPercentageAuto, Position, Style, TaffyAuto, TrackSizingFunction, auto,
    length, max_content, min_content, percent, zero,
};
use taffy::style::Overflow as TaffyOverflow;
use taffy::tree::LayoutOutput;
use taffy::{ResolveOrZero, compute_leaf_layout};

mod tree;
#[cfg(test)]
#[path = "taffy/tree_tests.rs"]
mod tree_tests;

use tree::{Calculations, LayoutTree};

use crate::content::{MeasureCtx, MeasureHost, PlaceCtx};
use crate::foundation::collections::{FastMap, FastSet};
use crate::foundation::geom::{Insets, Point, Rect, Size};
use crate::foundation::id::{Id, NodeId};
use crate::layout::engine::{LayoutInput, LayoutStore, NodeView, TextMeasure};
use crate::layout::{
    Align, AutoFlow, Constraints, Flow, Grow, JustifyContent as LayoutJustifyContent, LayoutEngine,
    LayoutStats, Len, MeasureResult, Overflow, Repeat, Sizing, Track, TrackBound,
};
use crate::text::InlineLayout;

/// The CSS engine, retaining solver caches for one store lifetime.
pub struct TaffyLayout<M: TextMeasure> {
    measure: M,
    remeasured: usize,
    revision: std::rc::Rc<()>,
    geometry_demand: u64,
    geometry_applied: u64,
    placed_scrolls: FastMap<NodeId, Point>,
    cache: SolverCache,
}

impl<M: TextMeasure> TaffyLayout<M> {
    pub fn new(measure: M) -> Self {
        Self {
            measure,
            remeasured: 0,
            revision: std::rc::Rc::new(()),
            geometry_demand: 1,
            geometry_applied: 0,
            placed_scrolls: FastMap::default(),
            cache: SolverCache::default(),
        }
    }
    pub(crate) fn revision(&self) -> &std::rc::Rc<()> {
        &self.revision
    }

    /// Whether placement could change geometry since the last full refresh.
    ///
    /// A solve always produces a new layout identity and opens demand again. A
    /// placement-only refresh may clear it after one successful pass; any later
    /// scroll, popup or editor movement must reopen it.
    #[doc(hidden)]
    pub fn has_geometry_demand(&self) -> bool {
        self.geometry_demand != self.geometry_applied
    }

    #[doc(hidden)]
    pub fn open_geometry_demand(&mut self) {
        self.geometry_demand = self.geometry_demand.wrapping_add(1);
    }

    /// Refresh placement consumers while retaining already solved boxes.
    pub fn refresh_geometry<S: LayoutStore>(&mut self, tree: &mut S, root: NodeId, viewport: Rect) {
        self.cache.bind(tree);
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!("[phase] geometry_updates=1");
        }
        self.refresh_scrolls(tree, root);
        if self.layout_virtual_slots(tree, root, viewport).is_none() {
            return;
        }
        tree.clear_platform_panels();
        // Anchors use visual coordinates, so scroll correction precedes placement.
        if crate::layout::placement::place_detached(self, tree, root).is_none() {
            return;
        }
        crate::layout::geometry::accumulate_offsets(tree, root, Point::ZERO);
        crate::layout::geometry::compute_masks(tree, root, viewport, viewport, viewport);
        tree.layout_promoted(self, viewport);
        self.remember_scrolls(tree, root);
        self.geometry_applied = self.geometry_demand;
    }

    pub(crate) fn refresh_scrolls<S: LayoutStore>(&mut self, tree: &mut S, node: NodeId) {
        self.refresh_scroll_branch(tree, node, Point::ZERO);
    }

    fn refresh_scroll_branch<S: LayoutStore>(
        &mut self,
        tree: &mut S,
        node: NodeId,
        inherited: Point,
    ) {
        let Some(view) = tree.geometry(node) else {
            return;
        };
        if inherited != Point::ZERO {
            tree.set_geometry_rect(node, view.rect.translate(inherited));
        }
        let mut scroll = Point::ZERO;
        if view.clip.is_scroll_container() {
            scroll = view.scroll;
            if !view.scroll_elastic {
                let extent = view.scroll_extent.unwrap_or(Size::ZERO);
                let inset = view.used_inset;
                let width = (view.rect.size.w - inset.left - inset.right).max(0.0);
                let height = (view.rect.size.h - inset.top - inset.bottom).max(0.0);
                scroll.x = if view.clip.x.is_scroll_container() {
                    scroll.x.clamp(0.0, (extent.w - width).max(0.0))
                } else {
                    0.0
                };
                scroll.y = if view.clip.y.is_scroll_container() {
                    scroll.y.clamp(0.0, (extent.h - height).max(0.0))
                } else {
                    0.0
                };
                tree.set_scroll(node, scroll);
            }
        }
        let previous = self
            .placed_scrolls
            .get(&node)
            .copied()
            .unwrap_or(Point::ZERO);
        let delta = inherited + Point::new(previous.x - scroll.x, previous.y - scroll.y);
        self.placed_scrolls.insert(node, scroll);
        for child in tree.layout_children(node) {
            self.refresh_scroll_branch(tree, child, delta);
        }
    }

    pub(crate) fn remember_scrolls<S: LayoutStore>(&mut self, tree: &S, root: NodeId) {
        self.placed_scrolls
            .retain(|id, _| tree.geometry(*id).is_some());
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if let Some(view) = tree.geometry(node) {
                self.placed_scrolls.insert(
                    node,
                    if view.clip.is_scroll_container() {
                        view.scroll
                    } else {
                        Point::ZERO
                    },
                );
            }
            pending.extend(tree.layout_children(node));
        }
    }

    pub(crate) fn layout_virtual_slots<S: LayoutStore>(
        &mut self,
        store: &mut S,
        root: NodeId,
        viewport: Rect,
    ) -> Option<()> {
        let geometry = store.geometry(root)?;
        if store.virtual_extent(root).is_some() {
            for slot in store.layout_children(root) {
                let Some(rectangle) = store.virtual_slot(slot) else {
                    continue;
                };
                let rectangle = rectangle.translate(geometry.rect.origin);
                let dirty = subtree_dirty(store, slot);
                if dirty {
                    let natural_height = store.virtual_natural_height(slot);
                    let room = Size::new(
                        rectangle.size.w,
                        if natural_height {
                            f32::INFINITY
                        } else {
                            rectangle.size.h
                        },
                    );
                    if self
                        .layout_detached(
                            store,
                            slot,
                            room,
                            DetachedLayout {
                                origin: rectangle.origin,
                                viewport,
                                width: Some(rectangle.size.w),
                                height: (!natural_height).then_some(rectangle.size.h),
                            },
                        )
                        .is_none()
                    {
                        log::error!("virtual slot layout failed");
                        return None;
                    }
                    store.set_subtree_layout_clean(slot);
                    self.remember_scrolls(store, slot);
                    continue;
                } else if let Some(previous) = store.geometry(slot) {
                    let delta = rectangle.origin - previous.rect.origin;
                    if delta != Point::ZERO {
                        store.set_geometry_rect(slot, previous.rect.translate(delta));
                        crate::layout::geometry::shift_subtree(store, slot, delta);
                    }
                }
                self.layout_virtual_slots(store, slot, viewport)?;
            }
        } else {
            for child in store.layout_children(root) {
                self.layout_virtual_slots(store, child, viewport)?;
            }
        }
        Some(())
    }
}

/// One node's result that Taffy does not retain: the baselines and intrinsic sizes the
/// engine still exposes to controls and tests.
#[derive(Clone, Copy, Default)]
struct MeasuredNode {
    result: MeasureResult,
}

struct CachedTree {
    tree: LayoutTree<NodeId>,
    map: FastMap<NodeId, taffy::NodeId>,
    free: Vec<taffy::NodeId>,
    measured: FastMap<NodeId, MeasuredNode>,
    offer: Option<(Constraints, Option<DetachedOffer>)>,
    content_versions: FastMap<NodeId, u64>,
}

impl Default for CachedTree {
    fn default() -> Self {
        Self {
            tree: LayoutTree::new(),
            map: FastMap::default(),
            free: Vec::new(),
            measured: FastMap::default(),
            offer: None,
            content_versions: FastMap::default(),
        }
    }
}

impl CachedTree {
    fn invalidate_branches<S: LayoutStore>(
        &mut self,
        store: &S,
        identities: impl IntoIterator<Item = NodeId>,
    ) {
        let mut visited = FastSet::default();
        for id in identities {
            let mut current = Some(id);
            while let Some(id) = current {
                if !visited.insert(id) {
                    break;
                }
                if let Some(slot) = self.map.get(&id) {
                    self.tree.invalidate(*slot);
                }
                current = store.geometry(id).and_then(|view| view.parent);
            }
        }
    }
}

#[derive(Default)]
struct SolverCache {
    owner: Option<std::rc::Weak<()>>,
    layout_revision: Option<u64>,
    #[cfg(test)]
    bind_scans: usize,
    entries: FastMap<(NodeId, bool), CachedTree>,
    suspended: bool,
    content_versions: FastMap<NodeId, u64>,
}

impl SolverCache {
    fn bind<S: LayoutStore>(&mut self, store: &S) {
        // A committed revision covers every layout-dirty transition; without one
        // the cache maps cannot contain new invalidation work.
        let owner = store.layout_identity();
        let same_owner = self
            .owner
            .as_ref()
            .zip(owner.as_ref())
            .is_some_and(|(old, new)| old.strong_count() > 0 && old.ptr_eq(new));
        if !same_owner {
            self.entries.clear();
            self.content_versions.clear();
            self.layout_revision = None;
        }
        let revision = store.layout_revision();
        if same_owner && revision.is_some() && self.layout_revision == revision {
            self.owner = owner;
            return;
        }
        #[cfg(test)]
        {
            self.bind_scans += 1;
        }
        self.owner = owner;
        self.layout_revision = revision;
        self.entries
            .retain(|(root, _), _| store.geometry(*root).is_some());
        self.content_versions
            .retain(|id, _| store.geometry(*id).is_some());
        for entry in self.entries.values_mut() {
            let dirty: Vec<_> = entry
                .map
                .keys()
                .copied()
                .filter(|id| store.geometry(*id).is_some_and(|view| view.dirty))
                .collect();
            entry.invalidate_branches(store, dirty);
        }
    }
}

struct Build<'a, S: LayoutStore> {
    store: &'a S,
    tree: LayoutTree<NodeId>,
    map: FastMap<NodeId, taffy::NodeId>,
    root_size: Size,
    /// Rows whose children no longer fit and which therefore stack along the cross axis.
    stacked: FastSet<NodeId>,
    /// The first pass keeps a switchable row's items at their own size, so an overflowing
    /// line is visible instead of being squeezed; the final pass shrinks as usual.
    probing: bool,
    detached: bool,
    seen: FastSet<NodeId>,
    changed: FastSet<NodeId>,
    free: Vec<taffy::NodeId>,
}

impl<S: LayoutStore> Build<'_, S> {
    fn child_count(&self, parent: NodeId) -> usize {
        self.store.child_count(parent)
    }

    fn build(
        &mut self,
        nid: NodeId,
        parent: Option<(NodeId, &NodeView<'_>)>,
    ) -> Option<taffy::NodeId> {
        let view = self.store.view(nid)?;
        let has_children = self.child_count(nid) > 0;
        let mut style = style_for(
            nid,
            &view,
            parent.map(|(id, _)| id),
            parent.map(|(_, view)| view),
            self.root_size,
            has_children,
            &self.stacked,
            self.probing,
            !self.detached,
            &mut self.tree.calculations,
        );
        if let Some(extent) = self.store.virtual_extent(nid) {
            style = Style {
                size: TSize {
                    width: auto(),
                    height: length(extent.h),
                },
                min_size: TSize {
                    width: zero(),
                    height: length(extent.h),
                },
                max_size: TSize {
                    width: auto(),
                    height: length(extent.h),
                },
                flex_shrink: 0.0,
                ..Style::DEFAULT
            };
        } else if let Some(slot) = self.store.virtual_slot(nid) {
            style.padding = TRect::zero();
            style.border = TRect::zero();
            style.margin = TRect::zero();
            let natural = self.store.virtual_natural_height(nid);
            style.size = TSize {
                width: length(slot.size.w),
                height: if natural { auto() } else { length(slot.size.h) },
            };
            style.min_size = TSize {
                width: length(slot.size.w),
                height: if natural { zero() } else { length(slot.size.h) },
            };
            style.max_size = TSize {
                width: length(slot.size.w),
                height: if natural { auto() } else { length(slot.size.h) },
            };
        }
        if parent.is_none() && self.detached {
            style.position = Position::Relative;
            style.inset = TRect {
                left: auto(),
                right: auto(),
                top: auto(),
                bottom: auto(),
            };
        }
        self.seen.insert(nid);
        let mut changed = view.dirty;
        let node = match self.map.get(&nid).copied() {
            Some(node) => {
                changed |= self.tree.update(node, style);
                node
            }
            None => {
                changed = true;
                let node = match self.free.pop() {
                    Some(node) => {
                        self.tree.recycle(node, style, nid);
                        node
                    }
                    None => self.tree.new_leaf(style, nid),
                };
                self.map.insert(nid, node);
                node
            }
        };
        if self.store.virtual_extent(nid).is_some() {
            self.tree.set_children(node, Vec::new());
        } else if view.content.is_none() {
            let count = self.child_count(nid);
            let mut children = Vec::with_capacity(count);
            for index in 0..count {
                let child = self.store.child_at(nid, index)?;
                if let Some(child_node) = self.build(child, Some((nid, &view))) {
                    children.push(child_node);
                }
            }
            changed |= !self.tree.children_match(node, &children);
            changed |= (0..count)
                .filter_map(|index| self.store.child_at(nid, index))
                .any(|child| self.changed.contains(&child));
            self.tree.set_children(node, children);
        } else {
            changed |= subtree_dirty(self.store, nid);
        }
        if changed {
            self.tree.invalidate(node);
            self.changed.insert(nid);
        }
        Some(node)
    }
}

fn subtree_dirty<S: LayoutStore>(store: &S, root: NodeId) -> bool {
    store.geometry(root).is_some_and(|view| view.dirty)
        || store
            .layout_children(root)
            .into_iter()
            .any(|child| subtree_dirty(store, child))
}

fn dimension(len: Len, calculations: &mut Calculations) -> Dimension {
    match len {
        Len::Px(value) if value.is_finite() => length(value),
        Len::Pct(value) if value.is_finite() => percent(value / 100.0),
        Len::Calc(value) => match value.resolve(None) {
            Some(px) => length(px),
            None => Dimension::calc(calculations.register(value)),
        },
        _ => auto(),
    }
}

fn length_percentage_auto(len: Len, calculations: &mut Calculations) -> LengthPercentageAuto {
    match len {
        Len::Px(value) if value.is_finite() => length(value),
        Len::Pct(value) if value.is_finite() => percent(value / 100.0),
        Len::Calc(value) => match value.resolve(None) {
            Some(px) => length(px),
            None => LengthPercentageAuto::calc(calculations.register(value)),
        },
        _ => auto(),
    }
}

/// A flex item's automatic minimum is its content floor, which is what the engine's
/// `min_content` clamp meant. A declared floor above zero stays a hard length.
fn min_dimension(
    axis: &crate::layout::AxisSizes,
    calculations: &mut Calculations,
) -> LengthPercentageAuto {
    if axis.min_stated {
        return length_percentage_auto(axis.min.clone(), calculations);
    }
    match axis.size {
        crate::layout::Sizing::Definite(_) => {
            length_percentage_auto(axis.min.clone(), calculations)
        }
        _ => match axis.min {
            Len::Px(value) if value > 0.0 => length(value),
            Len::Pct(value) if value > 0.0 => percent(value / 100.0),
            _ => auto(),
        },
    }
}

fn padding(value: f32) -> LengthPercentage {
    if value.is_finite() {
        length(value.max(0.0))
    } else {
        zero()
    }
}

/// A filling root takes the host's border box, so its padding and border sit inside it.
fn root_fill(
    size: f32,
    percentage_basis: f32,
    before_padding: Len,
    after_padding: Len,
    before_border: f32,
    after_border: f32,
) -> Dimension {
    if !size.is_finite() {
        return auto();
    }
    let padding = |len: Len| len.resolve(Some(percentage_basis)).unwrap_or(0.0).max(0.0);
    let content =
        size - padding(before_padding) - padding(after_padding) - before_border - after_border;
    length(content.max(0.0))
}

fn margin_rect(
    insets: crate::layout::LenInsets,
    calculations: &mut Calculations,
) -> TRect<LengthPercentageAuto> {
    TRect {
        left: length_percentage_auto(insets.left, calculations),
        right: length_percentage_auto(insets.right, calculations),
        top: length_percentage_auto(insets.top, calculations),
        bottom: length_percentage_auto(insets.bottom, calculations),
    }
}

fn padding_len(len: Len, calculations: &mut Calculations) -> LengthPercentage {
    match len {
        Len::Px(value) if value.is_finite() => length(value.max(0.0)),
        Len::Pct(value) if value.is_finite() => percent(value / 100.0),
        Len::Calc(value) => match value.resolve(None) {
            Some(px) => length(px.max(0.0)),
            None => LengthPercentage::calc(
                calculations.register(value.maximum(crate::layout::Calculation::px(0.0))),
            ),
        },
        _ => zero(),
    }
}

fn padding_rect(
    insets: crate::layout::LenInsets,
    calculations: &mut Calculations,
) -> TRect<LengthPercentage> {
    TRect {
        left: padding_len(insets.left, calculations),
        right: padding_len(insets.right, calculations),
        top: padding_len(insets.top, calculations),
        bottom: padding_len(insets.bottom, calculations),
    }
}

fn border_rect(insets: Insets) -> TRect<LengthPercentage> {
    TRect {
        left: padding(insets.left),
        right: padding(insets.right),
        top: padding(insets.top),
        bottom: padding(insets.bottom),
    }
}

fn inset_rect(
    insets: crate::layout::LenInsets,
    calculations: &mut Calculations,
) -> TRect<LengthPercentageAuto> {
    TRect {
        left: length_percentage_auto(insets.left, calculations),
        right: length_percentage_auto(insets.right, calculations),
        top: length_percentage_auto(insets.top, calculations),
        bottom: length_percentage_auto(insets.bottom, calculations),
    }
}

fn cross_align(align: f32, position: f32) -> AlignItems {
    if align >= 0.999 {
        return AlignItems::STRETCH;
    }
    if position <= 0.25 {
        AlignItems::START
    } else if position >= 0.75 {
        AlignItems::END
    } else {
        AlignItems::CENTER
    }
}

fn align_item(align: Option<Align>) -> Option<AlignItems> {
    align.map(|align| match align {
        Align::Stretch => AlignItems::STRETCH,
        Align::Start => AlignItems::START,
        Align::Center => AlignItems::CENTER,
        Align::End => AlignItems::END,
    })
}

fn grid_component(track: &Track, calculations: &mut Calculations) -> GridTemplateComponent<String> {
    match track {
        Track::Fixed(value) => {
            GridTemplateComponent::Single(TrackSizingFunction::from_length(*value))
        }
        Track::Auto => GridTemplateComponent::Single(TrackSizingFunction::AUTO),
        Track::Fr(value) => GridTemplateComponent::Single(TrackSizingFunction::from_fr(*value)),
        Track::MinContent => GridTemplateComponent::Single(min_content()),
        Track::MaxContent => GridTemplateComponent::Single(max_content()),
        Track::MinMax(min, max) => {
            let min = match min {
                TrackBound::Len(Len::Px(value)) => {
                    taffy::style::MinTrackSizingFunction::from_length(*value)
                }
                TrackBound::Len(Len::Pct(value)) => {
                    taffy::style::MinTrackSizingFunction::from_percent(*value / 100.0)
                }
                TrackBound::Len(Len::Auto) => taffy::style::MinTrackSizingFunction::AUTO,
                TrackBound::Len(Len::Calc(value)) => match value.resolve(None) {
                    Some(px) => taffy::style::MinTrackSizingFunction::from_length(px),
                    None => taffy::style::MinTrackSizingFunction::calc(
                        calculations.register(value.clone()),
                    ),
                },
                TrackBound::Fr(value) => {
                    let _ = value;
                    auto()
                }
            };
            let max = match max {
                TrackBound::Len(Len::Px(value)) => {
                    taffy::style::MaxTrackSizingFunction::from_length(*value)
                }
                TrackBound::Len(Len::Pct(value)) => {
                    taffy::style::MaxTrackSizingFunction::from_percent(*value / 100.0)
                }
                TrackBound::Len(Len::Auto) => taffy::style::MaxTrackSizingFunction::AUTO,
                TrackBound::Len(Len::Calc(value)) => match value.resolve(None) {
                    Some(px) => taffy::style::MaxTrackSizingFunction::from_length(px),
                    None => taffy::style::MaxTrackSizingFunction::calc(
                        calculations.register(value.clone()),
                    ),
                },
                TrackBound::Fr(value) => taffy::style::MaxTrackSizingFunction::from_fr(*value),
            };
            GridTemplateComponent::Single(taffy::geometry::MinMax { min, max })
        }
        Track::Repeat(count, inner) => {
            let repeat = taffy::style::GridTemplateRepetition {
                count: match count {
                    Repeat::Count(value) => taffy::style::RepetitionCount::Count(*value),
                    Repeat::AutoFill => taffy::style::RepetitionCount::AutoFill,
                    Repeat::AutoFit => taffy::style::RepetitionCount::AutoFit,
                },
                tracks: repeat_tracks(inner, calculations),
                line_names: Vec::new(),
            };
            GridTemplateComponent::Repeat(repeat)
        }
    }
}

/// Spell out the tracks one `repeat()` contributes.
///
/// CSS forbids a repeat inside a repeat, but the engine's type allows one. A fixed
/// nested count expands to its copies; an auto nested count contributes its group once,
/// because no count is available to multiply.
fn repeat_tracks(tracks: &[Track], calculations: &mut Calculations) -> Vec<TrackSizingFunction> {
    let mut out = Vec::new();
    for track in tracks {
        match track {
            Track::Repeat(Repeat::Count(count), inner) => {
                let group = repeat_tracks(inner, calculations);
                for _ in 0..*count {
                    out.extend(group.iter().copied());
                }
            }
            Track::Repeat(_, inner) => out.extend(repeat_tracks(inner, calculations)),
            other => out.push(track_sizing(other, calculations)),
        }
    }
    out
}

fn track_sizing(track: &Track, calculations: &mut Calculations) -> TrackSizingFunction {
    match grid_component(track, calculations) {
        GridTemplateComponent::Single(size) => size,
        // `repeat_tracks` has already expanded any nested repeat.
        GridTemplateComponent::Repeat(_) => TrackSizingFunction::AUTO,
    }
}

fn track_list(
    tracks: &[Track],
    calculations: &mut Calculations,
) -> Vec<GridTemplateComponent<String>> {
    tracks
        .iter()
        .map(|track| grid_component(track, calculations))
        .collect()
}

fn overflow(value: Overflow) -> TaffyOverflow {
    match value {
        Overflow::Visible => TaffyOverflow::Visible,
        Overflow::Clip => TaffyOverflow::Clip,
        Overflow::Hidden => TaffyOverflow::Hidden,
        Overflow::Scroll => TaffyOverflow::Scroll,
    }
}

fn justify_content(value: LayoutJustifyContent) -> JustifyContent {
    match value {
        LayoutJustifyContent::Normal => JustifyContent::NORMAL,
        LayoutJustifyContent::Start => JustifyContent::START,
        LayoutJustifyContent::End => JustifyContent::END,
        LayoutJustifyContent::FlexStart => JustifyContent::FLEX_START,
        LayoutJustifyContent::FlexEnd => JustifyContent::FLEX_END,
        LayoutJustifyContent::Center => JustifyContent::CENTER,
        LayoutJustifyContent::Stretch => JustifyContent::STRETCH,
        LayoutJustifyContent::SpaceBetween => JustifyContent::SPACE_BETWEEN,
        LayoutJustifyContent::SpaceAround => JustifyContent::SPACE_AROUND,
        LayoutJustifyContent::SpaceEvenly => JustifyContent::SPACE_EVENLY,
    }
}

fn auto_flow(flow: AutoFlow) -> GridAutoFlow {
    match flow {
        AutoFlow::Row => GridAutoFlow::Row,
        AutoFlow::Column => GridAutoFlow::Column,
        AutoFlow::RowDense => GridAutoFlow::RowDense,
        AutoFlow::ColumnDense => GridAutoFlow::ColumnDense,
    }
}

fn style_for(
    nid: NodeId,
    view: &NodeView<'_>,
    parent_id: Option<NodeId>,
    parent: Option<&NodeView<'_>>,
    root_size: Size,
    has_children: bool,
    stacked: &FastSet<NodeId>,
    probing: bool,
    fill_root: bool,
    calculations: &mut Calculations,
) -> Style {
    let layout = &view.layout;
    let mut style = Style::DEFAULT;
    style.box_sizing = match layout.box_model.sizing {
        crate::layout::BoxSizing::ContentBox => BoxSizing::ContentBox,
        crate::layout::BoxSizing::BorderBox => BoxSizing::BorderBox,
    };
    style.aspect_ratio = layout.aspect_ratio.filter(|ratio| *ratio > 0.0);
    // A child of a stacked row reads its alternate margin, which is how one child lines
    // up in either orientation.
    let margin = match (parent_id, &layout.box_model.margin_alt) {
        (Some(parent), Some(alt)) if stacked.contains(&parent) => alt.clone(),
        _ => layout.box_model.margin.clone(),
    };
    style.margin = margin_rect(margin, calculations);
    style.padding = padding_rect(layout.box_model.padding.clone(), calculations);
    style.border = border_rect(layout.box_model.border);
    // A relative node keeps its flow slot; its inset is a paint-time shift the engine folds
    // into `offset` after the solve. Handing it to Taffy as well would apply it twice.
    style.inset = if layout.placement.position == crate::layout::Position::Relative {
        TRect {
            left: auto(),
            right: auto(),
            top: auto(),
            bottom: auto(),
        }
    } else {
        inset_rect(layout.placement.inset.clone(), calculations)
    };
    style.gap = TSize {
        width: padding(layout.column_gap),
        height: padding(layout.row_gap),
    };
    style.justify_content = justify_content(layout.justify_content);
    style.overflow = TPoint {
        x: overflow(layout.clip.x),
        y: overflow(layout.clip.y),
    };
    // An overlay or a modal floats above the flow and takes no slot; the engine places it
    // after the solve, so Taffy only needs to keep it out of its siblings' line.
    let floating = layout.flow == Flow::Overlay || layout.modal.is_some();
    style.position = match layout.placement.position {
        crate::layout::Position::Static if floating => Position::Absolute,
        crate::layout::Position::Static => Position::Static,
        crate::layout::Position::Relative => Position::Relative,
        crate::layout::Position::Absolute => Position::Absolute,
        crate::layout::Position::Fixed => Position::Fixed,
    };
    let mut size_class = view.size_class();
    if layout.style_grow_x != Grow::No {
        size_class.grow_x = layout.style_grow_x;
    }
    if layout.style_grow_y != Grow::No {
        size_class.grow_y = layout.style_grow_y;
    }
    // A filling layer in a stack takes the content box, the way an absolutely positioned
    // box with `inset: 0` does; an auto grid track would otherwise size it to its content.
    let stack_child = parent.is_some_and(|parent| parent.layout.flow == Flow::Stack);
    let mut axis = |axis: crate::layout::AxisSize| {
        if axis.sizing == Sizing::Stretch {
            if stack_child { percent(1.0) } else { auto() }
        } else {
            dimension(declared_axis(axis), calculations)
        }
    };
    style.size = TSize {
        width: axis(size_class.width.clone()),
        height: axis(size_class.height.clone()),
    };
    // CSS `flex-basis` replaces the item's own size as the base on the main axis;
    // Taffy ignores it on a non-flex item, so it needs no flow test here.
    if let Some(basis) = &layout.flex_basis {
        style.flex_basis = length_percentage_auto(basis.clone(), calculations).into();
    }
    if let Some(shrink) = layout.flex_shrink {
        style.flex_shrink = shrink;
    }
    let axes = size_class.axes();
    style.min_size = TSize {
        width: min_dimension(&axes.0, calculations),
        height: min_dimension(&axes.1, calculations),
    };
    style.max_size = TSize {
        width: length_percentage_auto(axes.0.max, calculations),
        height: length_percentage_auto(axes.1.max, calculations),
    };

    style.display = match layout.flow {
        Flow::Row => {
            // A row that may stack keeps its single line unless the probe found it no
            // longer fits; then it becomes a column and keeps no line structure at all.
            style.flex_direction = if stacked.contains(&nid) {
                FlexDirection::Column
            } else {
                FlexDirection::Row
            };
            Display::Flex
        }
        Flow::Column => {
            style.flex_direction = FlexDirection::Column;
            Display::Flex
        }
        Flow::Grid => Display::Grid,
        Flow::Stack | Flow::Overlay => {
            style.display = Display::Grid;
            style.grid_template_rows =
                vec![GridTemplateComponent::Single(TrackSizingFunction::AUTO)];
            style.grid_template_columns =
                vec![GridTemplateComponent::Single(TrackSizingFunction::AUTO)];
            style.align_items = match layout.stack_align.1 {
                crate::layout::OverlayAlign::Start => AlignItems::START,
                crate::layout::OverlayAlign::Center => AlignItems::CENTER,
                crate::layout::OverlayAlign::End => AlignItems::END,
            };
            style.justify_items = match layout.stack_align.0 {
                crate::layout::OverlayAlign::Start => AlignItems::START,
                crate::layout::OverlayAlign::Center => AlignItems::CENTER,
                crate::layout::OverlayAlign::End => AlignItems::END,
            };
            Display::Grid
        }
        Flow::Box if has_children => {
            style.flex_direction = FlexDirection::Column;
            Display::Flex
        }
        Flow::Box => Display::Flex,
    };

    match layout.flow {
        Flow::Row | Flow::Column => {
            style.align_items = if layout.cross_baseline && layout.flow == Flow::Row {
                AlignItems::BASELINE
            } else {
                cross_align(layout.cross_align, layout.cross_pos)
            };
        }
        Flow::Grid => {
            if let Some(tracks) = view.tracks {
                style.grid_template_columns = track_list(&tracks.cols, calculations);
                style.grid_template_rows = track_list(&tracks.rows, calculations);
                style.grid_auto_flow = auto_flow(tracks.auto_flow);
            }
        }
        _ => {}
    }

    if fill_root && view.parent.is_none() {
        let axes = view.size_class().axes();
        // The root fills the window only when it asks for unbounded space (a `fill`, or a
        // hug with no ceiling); a capped hug keeps the extent its content measured.
        let grows = |axis: crate::layout::AxisSizes, grow: Grow| {
            grow != Grow::No || matches!(axis.max, Len::Auto)
        };
        let grows = grows(axes.0, size_class.grow_x) || grows(axes.1, size_class.grow_y);
        if grows {
            let padding = layout.box_model.padding.clone();
            let border = layout.box_model.border;
            style.size.width = if layout.box_model.sizing == crate::layout::BoxSizing::BorderBox {
                dimension(Len::Px(root_size.w), calculations)
            } else {
                root_fill(
                    root_size.w,
                    root_size.w,
                    padding.left,
                    padding.right,
                    border.left,
                    border.right,
                )
            };
            style.size.height = if layout.box_model.sizing == crate::layout::BoxSizing::BorderBox {
                dimension(Len::Px(root_size.h), calculations)
            } else {
                root_fill(
                    root_size.h,
                    root_size.w,
                    padding.top,
                    padding.bottom,
                    border.top,
                    border.bottom,
                )
            };
        }
    }

    if let Some(parent) = parent {
        if matches!(parent.layout.flow, Flow::Stack | Flow::Overlay) {
            style.grid_row = TLine {
                start: GridPlacement::Line(1.into()),
                end: GridPlacement::Line(2.into()),
            };
            style.grid_column = TLine {
                start: GridPlacement::Line(1.into()),
                end: GridPlacement::Line(2.into()),
            };
            style.align_self = align_item(layout.grid.align);
            style.justify_self = align_item(layout.grid.justify);
        } else if parent.layout.flow == Flow::Grid {
            if let Some(area) = layout.grid.area {
                style.grid_row = TLine {
                    start: GridPlacement::Line((area.row as i16 + 1).into()),
                    end: GridPlacement::Line((area.row as i16 + area.row_span as i16 + 1).into()),
                };
                style.grid_column = TLine {
                    start: GridPlacement::Line((area.col as i16 + 1).into()),
                    end: GridPlacement::Line((area.col as i16 + area.col_span as i16 + 1).into()),
                };
            } else {
                style.grid_row = TLine {
                    start: GridPlacement::Span(layout.grid.span.0.max(1) as u16),
                    end: GridPlacement::Auto,
                };
                style.grid_column = TLine {
                    start: GridPlacement::Span(layout.grid.span.1.max(1) as u16),
                    end: GridPlacement::Auto,
                };
            }
            style.align_self = align_item(layout.grid.align);
            style.justify_self = align_item(layout.grid.justify);
        } else if matches!(parent.layout.flow, Flow::Row | Flow::Column) {
            let grow = if parent.layout.flow == Flow::Row {
                size_class.grow_x
            } else {
                size_class.grow_y
            };
            apply_grow(&mut style, grow);
            // Measure a switchable row's items at their own size, so the probe can see a
            // line that overflows instead of an already-squeezed copy of it.
            if probing && parent.layout.flow == Flow::Row && parent.layout.switch_axis.is_some() {
                style.flex_shrink = 0.0;
            }
            // A scrolling parent measures its content at its own size; a flex item would
            // otherwise shrink to the scrollport and leave nothing to scroll.
            let scrolls = match parent.layout.flow {
                Flow::Row => parent.layout.clip.x == Overflow::Scroll,
                _ => parent.layout.clip.y == Overflow::Scroll,
            };
            if scrolls {
                style.flex_shrink = 0.0;
            }
            let cross_scrolls = match parent.layout.flow {
                Flow::Row => parent.layout.clip.y == Overflow::Scroll,
                _ => parent.layout.clip.x == Overflow::Scroll,
            };
            style.align_self = align_item(layout.grid.align).or_else(|| {
                // A scroll container lets its content keep its natural width instead of
                // stretching to the scrollport; otherwise the viewport would clip a copy
                // of the content that was already squeezed to its own size.
                cross_scrolls.then_some(AlignItems::START)
            });
        }
    }

    style
}

fn apply_grow(style: &mut Style, grow: Grow) {
    match grow {
        Grow::No => {
            style.flex_grow = 0.0;
        }
        Grow::Yes => {
            style.flex_grow = 1.0;
        }
        Grow::Flex(weight) => {
            style.flex_grow = weight;
        }
        Grow::Split(weight) => {
            style.flex_grow = weight;
            style.flex_basis = length(0.0);
        }
    }
}

fn declared_axis(axis: crate::layout::AxisSize) -> Len {
    match axis.sizing {
        Sizing::Definite(len) => len,
        _ => Len::Auto,
    }
}

fn solve_subtree<M: TextMeasure, S: LayoutStore>(
    store: &mut S,
    measure: &mut M,
    root: NodeId,
    constraints: Constraints,
    remeasured: &mut usize,
    cache: &mut SolverCache,
) -> Option<MeasuredNode> {
    solve_contents(store, measure, root, constraints, None, remeasured, cache)
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct DetachedLayout {
    pub origin: Point,
    pub viewport: Rect,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

#[derive(Clone, Copy, PartialEq)]
struct DetachedOffer {
    viewport_size: Size,
    width: Option<f32>,
    height: Option<f32>,
}

impl From<DetachedLayout> for DetachedOffer {
    fn from(layout: DetachedLayout) -> Self {
        Self {
            viewport_size: layout.viewport.size,
            width: layout.width,
            height: layout.height,
        }
    }
}

fn solve_contents<M: TextMeasure, S: LayoutStore>(
    store: &mut S,
    measure: &mut M,
    root: NodeId,
    constraints: Constraints,
    detached: Option<DetachedLayout>,
    remeasured: &mut usize,
    cache: &mut SolverCache,
) -> Option<MeasuredNode> {
    let previous = cache.suspended;
    cache.suspended |= any_switch_axis(store, root);
    let result = solve_cached_contents(
        store,
        measure,
        root,
        constraints,
        detached,
        remeasured,
        cache,
    );
    cache.suspended = previous;
    result
}

fn solve_cached_contents<M: TextMeasure, S: LayoutStore>(
    store: &mut S,
    measure: &mut M,
    root: NodeId,
    constraints: Constraints,
    detached: Option<DetachedLayout>,
    remeasured: &mut usize,
    cache: &mut SolverCache,
) -> Option<MeasuredNode> {
    // A row that may switch axes is decided from a probe solve, because the decision
    // depends on the sizes its children take. Re-probe until the stacked set settles so
    // nested switchable rows see the orientation their parent chose.
    let mut stacked = FastSet::default();
    if any_switch_axis(store, root) {
        for _ in 0..3 {
            let (mut entry, root_node) = build_taffy(
                store,
                root,
                constraints.max,
                stacked.clone(),
                true,
                detached.is_some(),
                CachedTree::default(),
            )?;
            let mut probe = FastMap::default();
            run_layout(
                store,
                measure,
                &mut entry.tree,
                root_node,
                constraints,
                detached,
                &mut probe,
                remeasured,
                cache,
            )?;
            let found = detect_stacked(store, &entry.tree, &entry.map);
            if found == stacked {
                break;
            }
            stacked = found;
        }
    }
    let key = (root, detached.is_some());
    let mut entry = if cache.suspended {
        CachedTree::default()
    } else {
        cache.entries.remove(&key).unwrap_or_default()
    };
    let overwritten: Vec<_> = entry
        .content_versions
        .iter()
        .filter_map(|(id, version)| {
            (cache.content_versions.get(id) != Some(version)).then_some(*id)
        })
        .collect();
    entry.invalidate_branches(store, overwritten);
    let offer = (constraints, detached.map(DetachedOffer::from));
    if entry.offer != Some(offer) {
        for node in entry.map.values().copied() {
            entry.tree.invalidate(node);
        }
    }
    entry.offer = Some(offer);
    let (mut entry, root_node) = build_taffy(
        store,
        root,
        constraints.max,
        stacked.clone(),
        false,
        detached.is_some(),
        entry,
    )?;
    run_layout(
        store,
        measure,
        &mut entry.tree,
        root_node,
        constraints,
        detached,
        &mut entry.measured,
        remeasured,
        cache,
    )?;
    let CachedTree {
        tree,
        map,
        measured,
        ..
    } = &entry;
    let root_layout = tree.layout(root_node)?;
    let root_size = Size::new(root_layout.size.width, root_layout.size.height);
    let root_origin = Rect::from_origin_size(
        detached.map_or(Point::ZERO, |layout| layout.origin),
        root_size,
    );
    write_tree(
        store,
        tree,
        map,
        measured,
        root,
        root_origin,
        constraints,
        &stacked,
    );
    let result = measured.get(&root).copied().unwrap_or(MeasuredNode {
        result: MeasureResult {
            size: root_size,
            min_content: root_size,
            max_content: root_size,
            content: root_size,
            baseline: 0.0,
        },
    });
    entry.content_versions.clear();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if let Some(version) = cache.content_versions.get(&id) {
            entry.content_versions.insert(id, *version);
        }
        pending.extend((0..store.child_count(id)).filter_map(|index| store.child_at(id, index)));
    }
    if !cache.suspended && cache.owner.is_some() {
        cache.entries.insert(key, entry);
    }
    Some(result)
}

fn build_taffy<S: LayoutStore>(
    store: &S,
    root: NodeId,
    root_size: Size,
    stacked: FastSet<NodeId>,
    probing: bool,
    detached: bool,
    mut entry: CachedTree,
) -> Option<(CachedTree, taffy::NodeId)> {
    // Bound obsolete calculation handles without ever recycling a live handle.
    if entry.tree.calculations.len() > entry.map.len().saturating_mul(32).max(256) {
        entry = CachedTree::default();
    }
    let retired: Vec<_> = entry
        .map
        .iter()
        .filter_map(|(id, slot)| store.view(*id).is_none().then_some((*id, *slot)))
        .collect();
    for (id, slot) in retired {
        entry.map.remove(&id);
        entry.measured.remove(&id);
        entry.tree.retire(slot);
        entry.free.push(slot);
    }
    let mut build = Build {
        store,
        tree: entry.tree,
        map: entry.map,
        free: entry.free,
        root_size,
        stacked,
        probing,
        detached,
        seen: FastSet::default(),
        changed: FastSet::default(),
    };
    let root_node = build.build(root, None)?;
    let unseen: Vec<_> = build
        .map
        .iter()
        .filter_map(|(id, slot)| (!build.seen.contains(id)).then_some((*id, *slot)))
        .collect();
    for (id, slot) in unseen {
        build.map.remove(&id);
        entry.measured.remove(&id);
        build.tree.retire(slot);
        build.free.push(slot);
    }
    for id in &build.changed {
        entry.measured.remove(id);
    }
    entry.tree = build.tree;
    entry.map = build.map;
    entry.free = build.free;
    Some((entry, root_node))
}

fn run_layout<M: TextMeasure, S: LayoutStore>(
    store: &mut S,
    measure: &mut M,
    tree: &mut LayoutTree<NodeId>,
    root_node: taffy::NodeId,
    constraints: Constraints,
    detached: Option<DetachedLayout>,
    measured: &mut FastMap<NodeId, MeasuredNode>,
    remeasured: &mut usize,
    cache: &mut SolverCache,
) -> Option<()> {
    let available = TSize {
        width: available(constraints.max.w),
        height: available(constraints.max.h),
    };
    let measure_node = |inputs, nid: &NodeId, style: &Style, resolve: &Calculations| {
        measure_leaf(
            store, measure, *nid, inputs, style, measured, remeasured, resolve, cache,
        )
    };
    match detached {
        Some(layout) => tree.compute_detached(
            root_node,
            available,
            TSize {
                width: layout.width,
                height: layout.height,
            },
            layout.viewport,
            layout.origin,
            measure_node,
        ),
        None => tree.compute_layout(root_node, available, measure_node),
    }
}

impl<M: TextMeasure> TaffyLayout<M> {
    pub(crate) fn layout_detached<S: LayoutStore>(
        &mut self,
        store: &mut S,
        root: NodeId,
        room: Size,
        layout: DetachedLayout,
    ) -> Option<Size> {
        let before = self.remeasured;
        solve_contents(
            store,
            &mut self.measure,
            root,
            Constraints::loose(room),
            Some(layout),
            &mut self.remeasured,
            &mut self.cache,
        )?;
        self.layout_virtual_slots(store, root, layout.viewport)?;
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!(
                "[phase] detached_layouts=1 measurements={}",
                self.remeasured - before
            );
        }
        store.view(root).map(|node| node.rect.size)
    }
}

fn any_switch_axis<S: LayoutStore>(store: &S, nid: NodeId) -> bool {
    if store
        .view(nid)
        .is_some_and(|node| node.layout.flow == Flow::Row && node.layout.switch_axis.is_some())
    {
        return true;
    }
    (0..store.child_count(nid))
        .filter_map(|index| store.child_at(nid, index))
        .any(|child| any_switch_axis(store, child))
}

/// Which switchable rows no longer fit on one line.
///
/// The probe kept their items at their own size, so a line wider than the row's content
/// box is a real overflow rather than flex shrink.
fn detect_stacked<S: LayoutStore>(
    store: &S,
    tree: &LayoutTree<NodeId>,
    map: &FastMap<NodeId, taffy::NodeId>,
) -> FastSet<NodeId> {
    let mut stacked = FastSet::default();
    for (&nid, &taffy_node) in map {
        let Some(view) = store.view(nid) else {
            continue;
        };
        let Some(switch) = view.layout.switch_axis else {
            continue;
        };
        if view.layout.flow != Flow::Row {
            continue;
        }
        let Some(layout) = tree.layout(taffy_node) else {
            continue;
        };
        let content_w = layout.size.width
            - layout.padding.left
            - layout.padding.right
            - layout.border.left
            - layout.border.right;
        let mut line = 0.0;
        let mut count = 0;
        let mut too_tall = false;
        for index in 0..store.child_count(nid) {
            let Some(child) = store.child_at(nid, index) else {
                continue;
            };
            let Some(&child_node) = map.get(&child) else {
                continue;
            };
            let Some(child_layout) = tree.layout(child_node) else {
                continue;
            };
            count += 1;
            line += child_layout.size.width + child_layout.margin.left + child_layout.margin.right;
            let cross =
                child_layout.size.height + child_layout.margin.top + child_layout.margin.bottom;
            too_tall |= switch.max_cross.is_some_and(|limit| cross > limit + 0.01);
        }
        if count > 1 {
            line += view.layout.column_gap * (count - 1) as f32;
        }
        let overflows = content_w.is_finite() && line > content_w + 0.01;
        if too_tall || overflows {
            stacked.insert(nid);
        }
    }
    stacked
}

fn available(value: f32) -> AvailableSpace {
    if value.is_finite() {
        AvailableSpace::Definite(value)
    } else {
        AvailableSpace::MaxContent
    }
}

fn measure_leaf<M: TextMeasure, S: LayoutStore>(
    store: &mut S,
    measure: &mut M,
    nid: NodeId,
    inputs: taffy::tree::LayoutInput,
    style: &Style,
    measured: &mut FastMap<NodeId, MeasuredNode>,
    remeasured: &mut usize,
    calculations: &Calculations,
    cache: &mut SolverCache,
) -> LayoutOutput {
    let resolve = |handle, basis| calculations.resolve(handle, basis);
    let padding = style
        .padding
        .resolve_or_zero(inputs.parent_size.width, resolve);
    let border = style
        .border
        .resolve_or_zero(inputs.parent_size.width, resolve);
    let padding_size = TSize {
        width: padding.left + padding.right,
        height: padding.top + padding.bottom,
    };
    // The measure protocol speaks outer box space; Taffy hands us content-box space.
    let inset_size = TSize {
        width: padding_size.width + border.left + border.right,
        height: padding_size.height + border.top + border.bottom,
    };
    let result = compute_leaf_layout(inputs, style, resolve, |_known, taffy_available| {
        // Taffy has already clamped this to the node's own declared size; the outer
        // space the engine measures against is that content box plus its inset.
        let available_space = TSize {
            width: taffy_available
                .width
                .map_definite_value(|w| w + inset_size.width),
            height: taffy_available
                .height
                .map_definite_value(|h| h + inset_size.height),
        };
        let Some(mut content) = store.take_content(nid) else {
            return TSize::ZERO;
        };
        let (size_class, box_model) = store
            .view(nid)
            .map(|view| (view.size_class(), view.layout.box_model))
            .unwrap_or_else(|| {
                (
                    crate::layout::SizeClass::fixed(0.0, 0.0),
                    crate::layout::BoxModel::default(),
                )
            });
        let available = Size::new(
            available_space.width.into_option().unwrap_or(f32::INFINITY),
            available_space
                .height
                .into_option()
                .unwrap_or(f32::INFINITY),
        );
        let decl_min = Size::new(
            resolve_min(size_class.width.sizes().min, inputs.parent_size.width),
            resolve_min(size_class.height.sizes().min, inputs.parent_size.height),
        );
        let decl_max = Size::new(
            resolve_max(size_class.width.sizes().max, inputs.parent_size.width),
            resolve_max(size_class.height.sizes().max, inputs.parent_size.height),
        );
        *remeasured += 1;
        let mut host = TaffyMeasureHost {
            store: &mut *store,
            measure: &mut *measure,
            node: nid,
            remeasured,
            cache,
        };
        let mut ctx = MeasureCtx {
            available,
            box_model,
            size_class,
            decl_min,
            decl_max,
            host: &mut host,
        };
        let mut measured_content = content.measure(&mut ctx);
        if taffy_available.width == AvailableSpace::MinContent {
            ctx.available.w = measured_content.min.w + border.left + border.right;
            measured_content = content.measure(&mut ctx);
        }
        let measured_width = match taffy_available.width {
            AvailableSpace::MinContent => measured_content.min.w,
            AvailableSpace::MaxContent => measured_content.max.w,
            AvailableSpace::Definite(_) => measured_content.content.w,
        };
        if taffy_available.width == AvailableSpace::MinContent {
            *remeasured += 1;
        }
        store.put_content(nid, content);
        let version = cache.content_versions.entry(nid).or_default();
        *version = version.wrapping_add(1);
        measured.insert(
            nid,
            MeasuredNode {
                result: MeasureResult {
                    size: measured_content.content,
                    min_content: measured_content.min,
                    max_content: measured_content.max,
                    content: measured_content.content,
                    baseline: measured_content.baseline,
                },
            },
        );
        // Taffy adds padding back and applies the declared size and bounds itself;
        // the measure function answers the content box only.
        TSize {
            width: (measured_width - padding_size.width).max(0.0),
            height: (measured_content.content.h - padding_size.height).max(0.0),
        }
    });
    measured.entry(nid).or_insert(MeasuredNode {
        result: MeasureResult {
            size: Size::new(result.size.width, result.size.height),
            min_content: Size::new(result.size.width, result.size.height),
            max_content: Size::new(result.size.width, result.size.height),
            content: Size::new(result.size.width, result.size.height),
            baseline: result.baselines.first.unwrap_or(0.0),
        },
    });
    LayoutOutput {
        baselines: result.baselines,
        ..result
    }
}

fn resolve_min(len: Len, basis: Option<f32>) -> f32 {
    len.resolve(basis).unwrap_or(0.0).max(0.0)
}

fn resolve_max(len: Len, basis: Option<f32>) -> f32 {
    len.resolve(basis).unwrap_or(f32::INFINITY)
}

struct TaffyMeasureHost<'a, M: TextMeasure, S: LayoutStore> {
    store: &'a mut S,
    measure: &'a mut M,
    node: NodeId,
    remeasured: &'a mut usize,
    cache: &'a mut SolverCache,
}

impl<M: TextMeasure, S: LayoutStore> MeasureHost for TaffyMeasureHost<'_, M, S> {
    fn shape(&mut self, block: &crate::text::TextBlock, wrap: f32) -> std::sync::Arc<InlineLayout> {
        self.measure.layout(block, wrap)
    }

    fn intrinsic(&mut self, block: &crate::text::TextBlock) -> (Size, Size) {
        self.measure.intrinsic(block)
    }

    fn find_child(&self, id: Id) -> Option<NodeId> {
        let child = self.store.find_by_id(id)?;
        (self.store.view(child)?.parent == Some(self.node)).then_some(child)
    }

    fn measure_child(&mut self, child: NodeId, constraints: Constraints) -> MeasureResult {
        let TaffyMeasureHost {
            store,
            measure,
            remeasured,
            cache,
            ..
        } = self;
        solve_subtree(
            &mut **store,
            &mut **measure,
            child,
            constraints,
            remeasured,
            cache,
        )
        .map(|node| node.result)
        .unwrap_or_default()
    }
}

fn write_tree<S: LayoutStore>(
    store: &mut S,
    tree: &LayoutTree<NodeId>,
    map: &FastMap<NodeId, taffy::NodeId>,
    measured: &FastMap<NodeId, MeasuredNode>,
    nid: NodeId,
    rect: Rect,
    slot: Constraints,
    stacked: &FastSet<NodeId>,
) {
    let Some(node) = store.view(nid) else {
        return;
    };
    let layout = node.layout;
    let has_content = node.content.is_some();
    let measured_result = measured.get(&nid).map(|node| node.result);
    // Taffy resolved the percentage padding and margin against the containing block,
    // so its layout is the single place the used edges come from.
    let used_inset = map
        .get(&nid)
        .and_then(|node| tree.layout(*node))
        .map(|layout| Insets {
            left: layout.padding.left + layout.border.left,
            top: layout.padding.top + layout.border.top,
            right: layout.padding.right + layout.border.right,
            bottom: layout.padding.bottom + layout.border.bottom,
        })
        .unwrap_or_default();
    if let Some(node_mut) = store.view_mut(nid) {
        node_mut.rect.origin = rect.origin;
        node_mut.rect.size = rect.size;
        *node_mut.used_inset = used_inset;
        *node_mut.flow_vertical = stacked.contains(&nid);
        if let Some(result) = measured_result {
            *node_mut.min_content = result.min_content;
            *node_mut.max_content = result.max_content;
            *node_mut.baseline = result.baseline;
        } else {
            *node_mut.min_content = rect.size;
            *node_mut.max_content = rect.size;
            *node_mut.baseline = 0.0;
        }
    }
    if let Some(extent) = store.virtual_extent(nid) {
        let result = MeasureResult {
            size: extent,
            min_content: extent,
            max_content: extent,
            content: extent,
            baseline: 0.0,
        };
        set_last_measure(store, nid, slot, extent, Some(result));
        if let Some(node_mut) = store.view_mut(nid) {
            *node_mut.min_content = extent;
            *node_mut.max_content = extent;
            *node_mut.baseline = 0.0;
            *node_mut.scroll_extent = None;
        }
        return;
    }
    if has_content {
        set_last_measure(store, nid, slot, rect.size, measured_result);
        place_holders(store, nid, rect, used_inset);
        return;
    }
    let count = store.child_count(nid);
    let mut children = Vec::with_capacity(count);
    for index in 0..count {
        let Some(child) = store.child_at(nid, index) else {
            continue;
        };
        let Some(child_taffy) = map.get(&child).copied() else {
            continue;
        };
        let Some(layout) = tree.layout(child_taffy) else {
            continue;
        };
        let mut layout = *layout;
        if let Some(location) = map
            .get(&nid)
            .and_then(|parent| tree.relative_location(child_taffy, *parent))
        {
            layout.location = location;
        }
        children.push((child, layout));
    }
    let mut extent = Size::ZERO;
    for (child, child_layout) in &children {
        // A detached child answers to its own containing block and must not inflate the
        // scroll extent of the box it happens to be declared under.
        if store.out_of_flow(*child)
            || store.view(*child).is_some_and(|node| {
                node.layout.flow == Flow::Overlay || node.layout.modal.is_some()
            })
        {
            continue;
        }
        extent.w = extent
            .w
            .max(child_layout.location.x - used_inset.left + child_layout.size.width);
        extent.h = extent
            .h
            .max(child_layout.location.y - used_inset.top + child_layout.size.height);
    }
    set_last_measure(
        store,
        nid,
        slot,
        rect.size,
        Some(MeasureResult {
            size: rect.size,
            min_content: extent,
            max_content: extent,
            content: extent,
            baseline: 0.0,
        }),
    );
    // A container's hug floor is the extent its content actually asked for. Keeping the
    // box size here made a pinned hug axis floor its own transition target and never walk
    // back down.
    if let Some(node_mut) = store.view_mut(nid) {
        *node_mut.min_content = extent;
        *node_mut.max_content = extent;
    }
    let mut scroll = if layout.clip.is_scroll_container() {
        layout.scroll
    } else {
        Point::ZERO
    };
    if layout.clip.is_scroll_container() {
        let viewport = Size::new(
            (rect.size.w - used_inset.left - used_inset.right).max(0.0),
            (rect.size.h - used_inset.top - used_inset.bottom).max(0.0),
        );
        if !layout.scroll_elastic {
            let limit = Point::new(
                if layout.clip.x.is_scroll_container() {
                    (extent.w - viewport.w).max(0.0)
                } else {
                    0.0
                },
                if layout.clip.y.is_scroll_container() {
                    (extent.h - viewport.h).max(0.0)
                } else {
                    0.0
                },
            );
            let clamped = Point::new(scroll.x.clamp(0.0, limit.x), scroll.y.clamp(0.0, limit.y));
            if (clamped.x - scroll.x).abs() > 0.01 || (clamped.y - scroll.y).abs() > 0.01 {
                scroll = clamped;
                store.set_scroll(nid, scroll);
            }
        }
        if let Some(node_mut) = store.view_mut(nid) {
            *node_mut.scroll_extent = Some(extent);
        }
    } else if let Some(mut node_mut) = store.view_mut(nid) {
        *node_mut.scroll_extent = None;
        node_mut.layout.scroll = Point::ZERO;
    }
    for (child, child_layout) in children {
        let child_constraints = child_slot(&layout, rect, used_inset);
        // Taffy's location is relative to the parent's border box and already includes
        // padding, borders and margins. Scrolling shifts the content after that.
        let child_rect = Rect::from_origin_size(
            Point::new(
                rect.origin.x + child_layout.location.x - scroll.x,
                rect.origin.y + child_layout.location.y - scroll.y,
            ),
            Size::new(child_layout.size.width, child_layout.size.height),
        );
        write_tree(
            store,
            tree,
            map,
            measured,
            child,
            child_rect,
            child_constraints,
            stacked,
        );
    }
}

fn set_last_measure<S: LayoutStore>(
    store: &mut S,
    nid: NodeId,
    slot: Constraints,
    size: Size,
    result: Option<MeasureResult>,
) {
    let result = result.unwrap_or(MeasureResult {
        size,
        min_content: size,
        max_content: size,
        content: size,
        baseline: 0.0,
    });
    if let Some(node) = store.view_mut(nid) {
        *node.last_measure = Some(crate::layout::LastMeasure {
            constraints: slot,
            result,
        });
    }
}

/// The space a parent offers one child: its content box, with the main axis unbounded
/// where the parent scrolls, matching how the engine measures scrolling content.
fn child_slot(parent: &LayoutInput, rect: Rect, used_inset: Insets) -> Constraints {
    let mut size = Size::new(
        (rect.size.w - used_inset.left - used_inset.right).max(0.0),
        (rect.size.h - used_inset.top - used_inset.bottom).max(0.0),
    );
    match parent.flow {
        Flow::Row if parent.clip.x == Overflow::Scroll => size.w = f32::INFINITY,
        Flow::Column if parent.clip.y == Overflow::Scroll => size.h = f32::INFINITY,
        _ => {}
    }
    Constraints::loose(size)
}

fn place_holders<S: LayoutStore>(store: &mut S, nid: NodeId, rect: Rect, used_inset: Insets) {
    let jobs = match store.view(nid) {
        Some(node) => match node.content {
            Some(content) => content.place_holders(&PlaceCtx {
                rect,
                inset: used_inset,
                wrap_width: node.wrap_width(),
                inline: node.inline(),
                find_child: &|id| store.find_by_id(id),
            }),
            None => Vec::new(),
        },
        None => return,
    };
    for (child, child_rect) in jobs {
        let previous = store
            .view(child)
            .map(|view| view.rect.origin)
            .unwrap_or(Point::ZERO);
        if let Some(node_mut) = store.view_mut(child) {
            *node_mut.rect = child_rect;
        }
        crate::layout::geometry::shift_subtree(store, child, child_rect.origin - previous);
    }
}

impl<M: TextMeasure> LayoutEngine for TaffyLayout<M> {
    fn solve<S: LayoutStore>(
        &mut self,
        tree: &mut S,
        root: NodeId,
        constraints: Constraints,
    ) -> LayoutStats {
        self.cache.bind(tree);
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!("[phase] layout_solves=1");
        }
        self.remeasured = 0;
        self.revision = std::rc::Rc::new(());
        self.geometry_demand = self.geometry_demand.wrapping_add(1);
        tree.clear_platform_panels();
        let mut stats = LayoutStats::default();
        if solve_subtree(
            tree,
            &mut self.measure,
            root,
            constraints,
            &mut self.remeasured,
            &mut self.cache,
        )
        .is_none()
        {
            tree.set_layout_clean();
            return stats;
        }
        let viewport = Rect::from_origin_size(Point::ZERO, constraints.max);
        if self.layout_virtual_slots(tree, root, viewport).is_none() {
            return stats;
        }
        if crate::layout::placement::place_detached(self, tree, root).is_none() {
            tree.set_layout_clean();
            return stats;
        }
        // Relative insets stay out of Taffy; the engine folds them into `offset` so hit
        // testing and paint share one origin.
        crate::layout::geometry::accumulate_offsets(tree, root, Point::ZERO);
        let viewport = tree
            .view(root)
            .map(|node| node.visual_rect())
            .unwrap_or(Rect::ZERO);
        crate::layout::geometry::compute_masks(tree, root, viewport, viewport, viewport);
        let promoted_viewport = if constraints.max.w.is_finite() && constraints.max.h.is_finite() {
            Rect::from_origin_size(Point::ZERO, constraints.max)
        } else {
            viewport
        };
        tree.layout_promoted(self, promoted_viewport);
        stats.measured = tree_count(tree, root);
        stats.remeasured = self.remeasured;
        tree.set_layout_clean();
        self.remember_scrolls(tree, root);
        self.geometry_applied = self.geometry_demand;
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!("[phase] measurements={}", stats.remeasured);
        }
        stats
    }
}

fn tree_count<S: LayoutStore>(tree: &S, nid: NodeId) -> usize {
    let mut count = 1;
    for index in 0..tree.child_count(nid) {
        if let Some(child) = tree.child_at(nid, index) {
            count += tree_count(tree, child);
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cx::Cx;
    use crate::layout::engine::MonospaceMeasure;
    use crate::layout::{AxisSwitch, LenInsets, SizeClass};
    use crate::reactive::anim::AnimStore;
    use crate::tree::element::div;
    use crate::tree::reconcile::Reconciler;
    use crate::tree::{Decl, NodeKind, Tree};
    use crate::{Keyed, ParentElement, Styled};

    fn solve(decl: Decl) -> Tree {
        let mut tree = Tree::new();
        tree.apply(&decl);
        let root = tree.root().expect("root");
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut tree, root, Constraints::loose(Size::new(400.0, 300.0)));
        tree
    }

    fn rect(tree: &Tree, id: &'static str) -> Rect {
        tree.get(tree.find_by_id(Id::str(id)).expect("node"))
            .expect("node")
            .rect
    }

    fn render_page(page: impl Into<crate::view::View>) -> Reconciler {
        let mut animations = AnimStore::new();
        let mut cx = Cx::new(&mut animations, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        tree.render(page, &mut cx);
        tree
    }

    fn page_rect(tree: &Reconciler, id: NodeId) -> Rect {
        tree.node(id).expect("node").element.state.layout.border_box
    }

    #[test]
    fn scroll_refresh_places_each_descendant_once_and_matches_a_fresh_solve() {
        struct CountedStore<'a> {
            tree: &'a mut Tree,
            writes: usize,
            geometry_reads: std::cell::Cell<usize>,
        }
        impl LayoutStore for CountedStore<'_> {
            fn root(&self) -> Option<NodeId> {
                self.tree.root()
            }
            fn view(&self, id: NodeId) -> Option<NodeView<'_>> {
                self.tree.view(id)
            }
            fn geometry(&self, id: NodeId) -> Option<crate::layout::engine::GeometryView> {
                self.geometry_reads.set(self.geometry_reads.get() + 1);
                self.tree.geometry(id)
            }
            fn layout_identity(&self) -> Option<std::rc::Weak<()>> {
                LayoutStore::layout_identity(self.tree)
            }
            fn view_mut(&mut self, id: NodeId) -> Option<crate::layout::engine::NodeViewMut<'_>> {
                self.writes += 1;
                self.tree.view_mut(id)
            }
            fn child_count(&self, parent: NodeId) -> usize {
                self.tree.child_count(parent)
            }
            fn child_at(&self, parent: NodeId, index: usize) -> Option<NodeId> {
                LayoutStore::child_at(self.tree, parent, index)
            }
            fn find_by_id(&self, id: Id) -> Option<NodeId> {
                self.tree.find_by_id(id)
            }
            fn set_layout_clean(&mut self) {
                self.tree.set_layout_clean();
            }
            fn take_content(
                &mut self,
                id: NodeId,
            ) -> Option<Box<dyn crate::content::RuntimeContent>> {
                LayoutStore::take_content(self.tree, id)
            }
            fn put_content(
                &mut self,
                id: NodeId,
                content: Box<dyn crate::content::RuntimeContent>,
            ) {
                LayoutStore::put_content(self.tree, id, content);
            }
            fn set_scroll(&mut self, id: NodeId, scroll: Point) {
                LayoutStore::set_scroll(self.tree, id, scroll);
            }
        }
        let declaration = |outer: f32, inner: f32| {
            let mut child = Decl::container(Id::str("leaf"), NodeKind::Box)
                .size(SizeClass::fixed(100.0, 360.0));
            for depth in 0..32 {
                child = Decl::container(Id::of(("chain", depth)), NodeKind::Column)
                    .size(SizeClass::fixed(
                        100.0,
                        if depth == 0 { 140.0 } else { 220.0 },
                    ))
                    .clip(if depth == 0 {
                        crate::layout::Clip {
                            x: Overflow::Hidden,
                            y: Overflow::Scroll,
                        }
                    } else {
                        crate::layout::Clip::VISIBLE
                    })
                    .scroll_y(if depth == 0 { inner } else { 0.0 })
                    .child(child);
            }
            Decl::container(Id::str("root"), NodeKind::Column)
                .size(SizeClass::fixed(100.0, 80.0))
                .clip(crate::layout::Clip {
                    x: Overflow::Hidden,
                    y: Overflow::Scroll,
                })
                .scroll_y(outer)
                .child(child)
        };
        let constraints = Constraints::loose(Size::new(100.0, 80.0));
        let mut tree = Tree::new();
        tree.apply(&declaration(0.0, 0.0));
        let root = tree.root().unwrap();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut tree, root, constraints);
        let inner = tree.find_by_id(Id::of(("chain", 0))).unwrap();
        for (outer_offset, inner_offset) in [(30.0, 40.0), (60.0, 10.0), (0.0, 0.0)] {
            LayoutStore::set_scroll(&mut tree, root, Point::new(0.0, outer_offset));
            LayoutStore::set_scroll(&mut tree, inner, Point::new(0.0, inner_offset));
            let mut counted = CountedStore {
                tree: &mut tree,
                writes: 0,
                geometry_reads: std::cell::Cell::new(0),
            };
            engine.refresh_scrolls(&mut counted, root);
            assert!(
                counted.writes <= 33,
                "placement wrote {} boxes for 33 descendants",
                counted.writes
            );
            counted.writes = 0;
            engine.refresh_scrolls(&mut counted, root);
            assert_eq!(
                counted.writes, 0,
                "a second consumer must not apply the same displacement twice"
            );
            engine.remember_scrolls(&counted, root);
            let mut fresh = Tree::new();
            fresh.apply(&declaration(outer_offset, inner_offset));
            let fresh_root = fresh.root().unwrap();
            TaffyLayout::new(MonospaceMeasure::default()).solve(
                &mut fresh,
                fresh_root,
                constraints,
            );
            for identity in [Id::str("leaf"), Id::of(("chain", 0)), Id::of(("chain", 20))] {
                assert_eq!(
                    tree.get(tree.find_by_id(identity).unwrap()).unwrap().rect,
                    fresh.get(fresh.find_by_id(identity).unwrap()).unwrap().rect,
                );
            }
        }
        let leaf = tree.find_by_id(Id::str("leaf")).unwrap();
        tree.invalidate_layout_node(leaf);
        let counted = CountedStore {
            tree: &mut tree,
            writes: 0,
            geometry_reads: std::cell::Cell::new(0),
        };
        engine.cache.bind(&counted);
        assert!(
            counted.geometry_reads.get() <= 102,
            "dirty ancestor propagation must be linear: {} geometry reads for 34 nodes",
            counted.geometry_reads.get()
        );
    }

    #[test]
    fn clean_cache_bind_skips_map_scans_until_layout_revision_changes() {
        let mut tree = render_page(div().fill());
        let root = tree.root().expect("root");
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut tree, root, Constraints::loose(Size::new(400.0, 300.0)));

        let scans = engine.cache.bind_scans;
        engine.cache.bind(&tree);
        assert_eq!(
            engine.cache.bind_scans, scans,
            "an unchanged committed layout must skip cache map scans"
        );

        tree.invalidate_layout();
        engine.cache.bind(&tree);
        assert_eq!(
            engine.cache.bind_scans,
            scans + 1,
            "a new layout revision must bind the dirty cache once"
        );
    }

    #[test]
    fn persistent_layout_matches_fresh_solves_and_reuses_unchanged_branches() {
        use crate::view::View;
        use crate::{Content, ContentChanges, Measured, PaintCtx};
        use std::cell::Cell;
        use std::rc::Rc;

        struct Payload {
            width: f32,
            calls: Rc<Cell<usize>>,
        }
        impl Content for Payload {
            type State = ();
            fn create_state(&self) {}
            fn update_state(&self, old: &Self, _: &mut ()) -> ContentChanges {
                if self.width != old.width {
                    ContentChanges::LAYOUT
                } else {
                    ContentChanges::empty()
                }
            }
            fn measure(&self, _: &mut (), context: &mut MeasureCtx<'_>) -> Measured {
                self.calls.set(self.calls.get() + 1);
                let size = Size::new(self.width.min(context.available.w), 17.0);
                Measured {
                    content: size,
                    min: Size::new(4.0, 17.0),
                    max: Size::new(self.width, 17.0),
                    baseline: 11.0,
                }
            }
            fn paint(&self, _: &(), _: &mut PaintCtx<'_>) {}
        }
        let calls = Rc::new(Cell::new(0));
        let stable_calls = Rc::new(Cell::new(0));
        let page = |step: usize| -> View {
            let stable = View::content(Payload {
                width: 70.0,
                calls: stable_calls.clone(),
            })
            .key("stable");
            let mut sizing = SizeClass::hug(0.0, 0.0);
            sizing.width = crate::layout::AxisSize {
                sizing: Sizing::Definite(Len::Calc(
                    crate::layout::Calculation::percentage(50.0)
                        .plus(crate::layout::Calculation::px(step as f32)),
                )),
                ..crate::layout::AxisSize::auto()
            };
            let changed = View::column()
                .key(if step == 4 { "replacement" } else { "changed" })
                .size(sizing)
                .child(View::content(Payload {
                    width: 40.0 + step as f32 * 9.0,
                    calls: calls.clone(),
                }))
                .child(View::text("a wrapping text branch with several words"));
            if step == 3 {
                View::column().child(changed).child(stable).into()
            } else {
                View::column().child(stable).child(changed).into()
            }
        };
        let mut store = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let mut animation = AnimStore::new();
        for step in [0, 0, 1, 2, 3, 4, 5].into_iter().chain(6..270) {
            let mut context = Cx::new(&mut animation, step as u64, 400, 300, 0.0, 0.0, 1.0, None);
            store.render(page(step), &mut context);
            let root = store.root().unwrap();
            let constraints =
                Constraints::loose(Size::new(if step == 5 { 280.0 } else { 400.0 }, 300.0));
            let before = calls.get();
            let stable_before = stable_calls.get();
            let stats = engine.solve(&mut store, root, constraints);
            if before > 0 && step == 0 {
                assert_eq!(
                    stats.remeasured, 0,
                    "an identical solve must reuse all measurements"
                );
                assert_eq!(calls.get(), before);
            }
            if step == 1 {
                assert_eq!(
                    stable_calls.get(),
                    stable_before,
                    "editing a sibling must retain the stable leaf"
                );
            }
            let mut fresh = render_page(page(step));
            let fresh_root = fresh.root().unwrap();
            TaffyLayout::new(MonospaceMeasure::default()).solve(
                &mut fresh,
                fresh_root,
                constraints,
            );
            fn snapshot(store: &Reconciler, root: NodeId) -> Vec<(Rect, Size, Size, f32, Insets)> {
                let mut result = Vec::new();
                fn visit(
                    store: &Reconciler,
                    id: NodeId,
                    result: &mut Vec<(Rect, Size, Size, f32, Insets)>,
                ) {
                    let view = store.view(id).unwrap();
                    result.push((
                        view.rect,
                        view.min_content,
                        view.max_content,
                        view.baseline,
                        view.used_inset,
                    ));
                    for index in 0..store.child_count(id) {
                        visit(store, store.child_at(id, index).unwrap(), result);
                    }
                }
                visit(store, root, &mut result);
                result
            }
            assert_eq!(
                snapshot(&store, root),
                snapshot(&fresh, fresh_root),
                "step {step}"
            );
            if step == 2 {
                store.invalidate_layout();
                assert!(
                    engine.solve(&mut store, root, constraints).remeasured > 0,
                    "font and scale invalidation must reach otherwise equal inputs"
                );
            }
        }
        let mut other = render_page(page(6));
        let root = other.root().unwrap();
        assert!(
            engine
                .solve(
                    &mut other,
                    root,
                    Constraints::loose(Size::new(400.0, 300.0))
                )
                .remeasured
                > 0
        );
    }

    #[test]
    fn persistent_layout_preserves_nested_and_detached_content_across_offers() {
        use crate::layout::{Anchor, OverlayPlacement};
        use crate::text::{AtomBox, TextBlock, TextStyle};
        fn text(id: &'static str, body: String, child: Option<Decl>) -> Decl {
            let mut block = TextBlock::plain(body, TextStyle::new(10.0));
            let mut result = Decl::container(Id::str(id), NodeKind::Text);
            if let Some(child) = child {
                block.atoms = vec![AtomBox::new(1, Size::ZERO).holder(child.id)];
                result.children.push(std::rc::Rc::new(child));
            }
            result.data = crate::NodeData::Text {
                ink: crate::Color::BLACK,
                block: std::sync::Arc::new(block),
                caret: None,
                selection: None,
                composing: None,
                nowrap: false,
                inline: None,
                wrap_width: crate::content::WrapWidth::Exact(f32::INFINITY),
            };
            result
        }
        let declaration = |step: usize| {
            let holder = Decl::container(Id::str("holder"), NodeKind::Column)
                .child(text(
                    "holder-text",
                    "nested words need wrapping".into(),
                    None,
                ))
                .size(SizeClass::fixed(25.0 + step as f32 * 5.0, 24.0));
            let paragraph = text(
                "paragraph",
                format!("a{}some trailing words", crate::text::OBJECT),
                Some(holder),
            );
            let panel = Decl::container(Id::str("panel"), NodeKind::Column)
                .size(SizeClass::fixed(140.0, 85.0))
                .overlay(
                    OverlayPlacement::below(Anchor::Node(Id::str("anchor")))
                        .match_anchor_width(true),
                )
                .child(text(
                    "panel-text",
                    "the panel wraps differently at each anchor width".into(),
                    None,
                ))
                .child(
                    Decl::container(Id::str("fixed"), NodeKind::Box)
                        .size(SizeClass::fixed(9.0, 9.0))
                        .fixed()
                        .inset(LenInsets {
                            left: Len::Auto,
                            top: Len::Auto,
                            right: Len::Pct(10.0),
                            bottom: Len::Pct(10.0),
                        }),
                );
            let mut flow = Decl::container(
                Id::str("flow"),
                if step % 2 == 0 {
                    NodeKind::Row
                } else {
                    NodeKind::Grid
                },
            )
            .child(paragraph)
            .child(text("sibling", "a second wrapping branch".into(), None));
            if step == 3 {
                flow = flow.switch_axis(AxisSwitch {
                    max_cross: Some(30.0),
                });
            }
            Decl::container(Id::str("root"), NodeKind::Column)
                .size(SizeClass::fixed(300.0 + step as f32 * 7.0, 260.0))
                .child(
                    Decl::container(Id::str("anchor"), NodeKind::Box)
                        .size(SizeClass::fixed(60.0 + step as f32 * 13.0, 20.0))
                        .offset(step as f32, 5.0),
                )
                .child(flow)
                .child(panel)
        };
        type NodeSnapshot = (Id, Rect, Size, Size, f32, Insets, Option<Size>, Vec<Rect>);
        fn snapshot(tree: &Tree) -> Vec<NodeSnapshot> {
            fn walk(tree: &Tree, id: NodeId, result: &mut Vec<NodeSnapshot>) {
                let node = tree.get(id).unwrap();
                let lines = node
                    .inline()
                    .map(|inline| {
                        inline
                            .lines
                            .iter()
                            .map(|line| Rect::new(line.baseline, line.y, line.width, line.height))
                            .collect()
                    })
                    .unwrap_or_default();
                result.push((
                    node.id,
                    node.rect,
                    node.min_content,
                    node.max_content,
                    node.baseline,
                    node.used_inset,
                    node.scroll_extent,
                    lines,
                ));
                for index in 0..tree.child_count(id) {
                    walk(
                        tree,
                        LayoutStore::child_at(tree, id, index).unwrap(),
                        result,
                    );
                }
            }
            let mut result = Vec::new();
            walk(tree, tree.root().unwrap(), &mut result);
            result
        }
        let mut tree = Tree::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        for step in [0, 0, 1, 2, 3, 4, 4, 0].into_iter().chain(5..25) {
            let declaration = declaration(step);
            let constraints = Constraints::loose(Size::new(400.0, 300.0));
            tree.apply(&declaration);
            let root = tree.root().unwrap();
            engine.solve(&mut tree, root, constraints);
            assert!(rect(&tree, "holder").size.w > 0.0);
            assert_eq!(
                rect(&tree, "holder-text").origin,
                rect(&tree, "holder").origin,
                "placing an inline holder must move its descendants"
            );
            assert!(
                !tree
                    .get(tree.find_by_id(Id::str("panel-text")).unwrap())
                    .unwrap()
                    .inline()
                    .unwrap()
                    .lines
                    .is_empty()
            );
            let mut fresh = Tree::new();
            fresh.apply(&declaration);
            let root = fresh.root().unwrap();
            TaffyLayout::new(MonospaceMeasure::default()).solve(&mut fresh, root, constraints);
            assert_eq!(snapshot(&tree), snapshot(&fresh), "step {step}");
            let root = tree.root().unwrap();
            engine.refresh_geometry(&mut tree, root, Rect::new(0.0, 0.0, 400.0, 300.0));
            assert_eq!(snapshot(&tree), snapshot(&fresh), "geometry refresh {step}");
        }
    }

    #[test]
    fn a_detached_subtree_reflows_at_its_anchor_width_and_keeps_the_fixed_viewport() {
        use crate::layout::{Anchor, BoxModel, OverlayPlacement, Presentation};

        for presentation in [Presentation::Parent, Presentation::Platform] {
            let mut panel = Decl::container(Id::str("panel"), NodeKind::Column)
                .size(SizeClass::fixed(160.0, 80.0))
                .overlay(
                    OverlayPlacement::below(Anchor::Node(Id::str("anchor")))
                        .match_anchor_width(true)
                        .presentation(presentation),
                )
                .child(
                    Decl::container(Id::str("fill"), NodeKind::Box).size(SizeClass {
                        width: crate::layout::AxisSize::fill(0.0, 0.0),
                        height: crate::layout::AxisSize::fixed(20.0),
                        grow_x: Grow::Yes,
                        grow_y: Grow::No,
                    }),
                )
                .child(
                    Decl::container(Id::str("fixed"), NodeKind::Box)
                        .size(SizeClass::fixed(12.0, 12.0))
                        .fixed()
                        .inset(LenInsets {
                            left: Len::Auto,
                            top: Len::Auto,
                            right: Len::Pct(10.0),
                            bottom: Len::Pct(10.0),
                        }),
                );
            panel.box_model = BoxModel {
                sizing: crate::layout::BoxSizing::BorderBox,
                border: Insets::all(4.0),
                ..BoxModel::default()
            };
            let declaration = Decl::container(Id::str("root"), NodeKind::Column)
                .size(SizeClass::fixed(400.0, 300.0))
                .child(
                    Decl::container(Id::str("anchor"), NodeKind::Box)
                        .size(SizeClass::fixed(100.0, 20.0))
                        .offset(70.0, 20.0),
                )
                .child(panel);
            let mut tree = Tree::new();
            tree.apply(&declaration);
            tree.set_panel_surfaces(true);
            let root = tree.root().unwrap();
            TaffyLayout::new(MonospaceMeasure::default()).solve(
                &mut tree,
                root,
                Constraints::loose(Size::new(400.0, 300.0)),
            );
            assert_eq!(rect(&tree, "panel"), Rect::new(70.0, 40.0, 100.0, 80.0));
            assert_eq!(rect(&tree, "fill").size.w, 92.0);
            assert_eq!(rect(&tree, "fixed"), Rect::new(348.0, 258.0, 12.0, 12.0));
        }
    }

    #[test]
    fn a_declared_aspect_ratio_sizes_the_auto_axis() {
        use crate::view::View;

        let mut store = render_page(
            View::column()
                .size(SizeClass::fixed(400.0, 300.0))
                .child(View::column().width(120.0).aspect_ratio(2.0)),
        );
        let root = store.root().expect("root");
        let child = store.node(root).expect("root").children[0];
        assert_eq!(
            store
                .node(child)
                .expect("child")
                .element
                .layout
                .aspect_ratio,
            Some(2.0)
        );
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut store,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        assert_eq!(page_rect(&store, child).size, Size::new(120.0, 60.0));
    }

    #[test]
    fn intrinsic_leaf_measurements_keep_min_and_max_content_distinct() {
        use crate::text::TextBlock;
        use crate::view::View;

        struct WordMeasure(MonospaceMeasure);

        impl TextMeasure for WordMeasure {
            fn layout(&mut self, block: &TextBlock, width: f32) -> std::sync::Arc<InlineLayout> {
                self.0.layout(block, width)
            }

            fn intrinsic(&mut self, block: &TextBlock) -> (Size, Size) {
                let max = self.0.measure(block, f32::INFINITY);
                (Size::new(max.w * 2.0 / 5.0, max.h), max)
            }
        }

        let mut store = render_page(View::from(View::text("aa bb").padding(Insets::all(2.0))));
        let root = store.root().expect("root");
        let mut measure = WordMeasure(MonospaceMeasure::default());
        let mut measured = FastMap::default();
        let mut remeasured = 0;
        let style = Style {
            padding: TRect::length(2.0),
            ..Style::DEFAULT
        };
        let mut widths = Vec::new();
        let mut heights = Vec::new();
        for width in [AvailableSpace::MinContent, AvailableSpace::MaxContent] {
            let output = measure_leaf(
                &mut store,
                &mut measure,
                root,
                taffy::tree::LayoutInput {
                    run_mode: taffy::tree::RunMode::ComputeSize,
                    available_space: TSize {
                        width,
                        height: AvailableSpace::MaxContent,
                    },
                    ..taffy::tree::LayoutInput::HIDDEN
                },
                &style,
                &mut measured,
                &mut remeasured,
                &Calculations::default(),
                &mut SolverCache::default(),
            );
            widths.push(output.size.width);
            heights.push(output.size.height);
        }
        assert!(
            widths[0] < widths[1],
            "min/max-content must not both measure unwrapped: {widths:?}"
        );
        assert!(
            heights[0] > heights[1],
            "the min-content height must use its narrower wrap: {heights:?}"
        );
        let result = measured.get(&root).expect("measured leaf").result;
        assert_eq!(widths, vec![result.min_content.w, result.max_content.w]);
    }

    #[test]
    fn a_column_stacks_its_children_inside_padding() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Column)
                .size(SizeClass::fixed(200.0, 200.0))
                .padding(Insets::all(10.0))
                .child(
                    Decl::container(Id::str("a"), NodeKind::Box).size(SizeClass::fixed(40.0, 20.0)),
                )
                .child(
                    Decl::container(Id::str("b"), NodeKind::Box).size(SizeClass::fixed(60.0, 30.0)),
                ),
        );
        assert_eq!(rect(&tree, "a").origin, Point::new(10.0, 10.0));
        assert_eq!(rect(&tree, "b").origin, Point::new(10.0, 30.0));
        // The declared size is the content box; padding adds to the outer box.
        assert_eq!(rect(&tree, "root").size, Size::new(220.0, 220.0));
    }

    #[test]
    fn a_row_shares_spare_space_with_its_grower() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Row)
                .size(SizeClass::fixed(200.0, 40.0))
                .child(
                    Decl::container(Id::str("fixed"), NodeKind::Box)
                        .size(SizeClass::fixed(50.0, 10.0)),
                )
                .child(
                    Decl::container(Id::str("grow"), NodeKind::Box).size(SizeClass {
                        width: crate::layout::AxisSize::hug(0.0, 0.0),
                        height: crate::layout::AxisSize::hug(0.0, 10.0),
                        grow_x: Grow::Yes,
                        grow_y: Grow::No,
                    }),
                ),
        );
        assert_eq!(rect(&tree, "grow").origin.x, 50.0);
        assert_eq!(rect(&tree, "grow").size.w, 150.0);
    }

    #[test]
    fn a_flex_basis_replaces_the_items_declared_width() {
        let mut tree = render_page(
            div()
                .row()
                .size(SizeClass::fixed(200.0, 40.0))
                .child(div().size(SizeClass::hug(0.0, 10.0)))
                .child(div().size(SizeClass::fixed(20.0, 10.0))),
        );
        let root = tree.root().expect("root");
        let basis = tree.node(root).expect("root").children[0];
        tree.node_mut(basis)
            .expect("basis")
            .element
            .layout
            .flex_basis = Some(Len::Px(120.0));
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut tree, root, Constraints::loose(Size::new(200.0, 40.0)));
        assert_eq!(page_rect(&tree, basis).size.w, 120.0);
    }

    #[test]
    fn a_narrow_scrollport_does_not_let_two_columns_force_the_content_wider() {
        use crate::layout::{Clip, Overflow};
        use crate::tree::attributes::NodeElement;

        let mut tree =
            render_page(
                div()
                    .row()
                    .size(SizeClass::fixed(480.0, 900.0))
                    .child(div().size(SizeClass::fixed(220.0, 900.0)))
                    .child(
                        div()
                            .column()
                            .node_id(Id::str("content"))
                            .size(SizeClass {
                                width: crate::layout::AxisSize::fill(0.0, 0.0),
                                height: crate::layout::AxisSize::fill(0.0, 0.0),
                                grow_x: crate::layout::Grow::Split(1.0),
                                grow_y: crate::layout::Grow::No,
                            })
                            .min_width(0.0)
                            .child(
                                div()
                                    .column()
                                    .clip(Clip {
                                        x: Overflow::Hidden,
                                        y: Overflow::Scroll,
                                    })
                                    .size(SizeClass {
                                        width: crate::layout::AxisSize::fill(0.0, 0.0),
                                        height: crate::layout::AxisSize::fill(0.0, 0.0),
                                        grow_x: crate::layout::Grow::No,
                                        grow_y: crate::layout::Grow::Split(1.0),
                                    })
                                    .child(
                                        div()
                                            .column()
                                            .node_id(Id::str("page"))
                                            .size(SizeClass {
                                                width: crate::layout::AxisSize::sized(Len::Pct(
                                                    100.0,
                                                )),
                                                ..SizeClass::hug(0.0, 0.0)
                                            })
                                            .child(
                                                div()
                                                    .row()
                                                    .node_id(Id::str("flow"))
                                                    .size(SizeClass {
                                                        width: crate::layout::AxisSize::sized(
                                                            Len::Pct(100.0),
                                                        ),
                                                        ..SizeClass::hug(0.0, 0.0)
                                                    })
                                                    .min_width(0.0)
                                                    .max_width(1132.0)
                                                    .padding(16.0)
                                                    .gap(12.0)
                                                    .child(
                                                        div()
                                                            .column()
                                                            .node_id(Id::str("column-a"))
                                                            .min_width(0.0)
                                                            .max_width(560.0)
                                                            .child(div().size(SizeClass::fixed(
                                                                322.0, 40.0,
                                                            ))),
                                                    )
                                                    .child(
                                                        div()
                                                            .column()
                                                            .node_id(Id::str("column-b"))
                                                            .min_width(0.0)
                                                            .max_width(560.0)
                                                            .child(div().size(SizeClass::fixed(
                                                                322.0, 40.0,
                                                            ))),
                                                    ),
                                            ),
                                    ),
                            ),
                    ),
            );
        for id in ["column-a", "column-b"] {
            let node = tree.find_by_id(Id::str(id)).unwrap();
            let layout = &mut tree.node_mut(node).unwrap().element.layout;
            layout.flex_basis = Some(Len::Px(0.0));
            layout.size_class.grow_x = crate::layout::Grow::Split(1.0);
        }
        let flow = tree.find_by_id(Id::str("flow")).unwrap();
        tree.node_mut(flow).unwrap().element.layout.box_model.sizing =
            crate::layout::BoxSizing::BorderBox;
        let root = tree.root().expect("root");
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut tree, root, Constraints::loose(Size::new(480.0, 900.0)));
        let content = tree.find_by_id(Id::str("content")).unwrap();
        assert_eq!(page_rect(&tree, content).size.w, 260.0);
        let flow = tree.find_by_id(Id::str("flow")).unwrap();
        assert_eq!(page_rect(&tree, flow).size.w, 260.0);
        let column = tree.find_by_id(Id::str("column-a")).unwrap();
        assert_eq!(page_rect(&tree, column).size.w, 108.0);
    }

    #[test]
    fn a_computed_length_reaches_retained_layout_and_keeps_an_indefinite_basis() {
        use crate::layout::{AxisSize, Calculation};

        let expression = Calculation::percentage(100.0).plus(Calculation::px(-20.0));
        let mut tree = render_page(
            div().size(SizeClass::fixed(600.0, 200.0)).child(
                div().size(SizeClass::fixed(240.0, 100.0)).child(
                    div()
                        .size(SizeClass {
                            width: AxisSize::sized(expression.clone().into()),
                            height: AxisSize::fixed(10.0),
                            ..SizeClass::hug(0.0, 0.0)
                        })
                        .padding(LenInsets::new(
                            Len::Px(0.0),
                            Calculation::percentage(10.0).into(),
                            Len::Px(0.0),
                            Calculation::percentage(10.0).into(),
                        )),
                ),
            ),
        );
        let root = tree.root().expect("root");
        let parent = tree.node(root).expect("root").children[0];
        let child = tree.node(parent).expect("parent").children[0];
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        for (width, used_width, used_height) in [(240.0, 220.0, 58.0), (320.0, 300.0, 74.0)] {
            tree.node_mut(parent)
                .expect("parent")
                .element
                .layout
                .size_class
                .width = AxisSize::fixed(width);
            engine.solve(&mut tree, root, Constraints::loose(Size::new(600.0, 200.0)));
            assert_eq!(
                page_rect(&tree, child).size,
                Size::new(used_width, used_height)
            );
        }

        let mut intrinsic = render_page(
            div().size(SizeClass::hug(0.0, 0.0)).child(
                div()
                    .size(SizeClass {
                        width: AxisSize::sized(expression.into()),
                        height: AxisSize::fixed(10.0),
                        ..SizeClass::hug(0.0, 0.0)
                    })
                    .child(div().size(SizeClass::fixed(40.0, 10.0))),
            ),
        );
        let root = intrinsic.root().expect("root");
        let child = intrinsic.node(root).expect("root").children[0];
        engine.solve(
            &mut intrinsic,
            root,
            Constraints::loose(Size::new(f32::INFINITY, f32::INFINITY)),
        );
        assert_eq!(page_rect(&intrinsic, child).size.w, 40.0);
        let constant = Len::from(Calculation::px(10.0).plus(Calculation::px(5.0)));
        assert_eq!(constant, Len::Px(15.0));
    }

    #[test]
    fn a_zero_flex_shrink_keeps_its_item_from_absorbing_the_deficit() {
        let item = || {
            div().size(SizeClass {
                width: crate::layout::AxisSize::sized(Len::Px(80.0)),
                height: crate::layout::AxisSize::fixed(10.0),
                ..SizeClass::hug(0.0, 0.0)
            })
        };
        let mut tree = render_page(
            div()
                .row()
                .size(SizeClass::fixed(100.0, 40.0))
                .child(item())
                .child(item()),
        );
        let root = tree.root().expect("root");
        let children = tree.node(root).expect("root").children.clone();
        tree.node_mut(children[0])
            .expect("rigid")
            .element
            .layout
            .flex_shrink = Some(0.0);
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut tree, root, Constraints::loose(Size::new(100.0, 40.0)));
        assert_eq!(page_rect(&tree, children[0]).size.w, 80.0);
        assert_eq!(page_rect(&tree, children[1]).size.w, 20.0);
    }

    #[test]
    fn a_menu_shortcut_keeps_its_natural_width_while_the_label_yields() {
        use crate::tree::attributes::NodeElement;

        let mut tree = render_page(
            div()
                .row()
                .size(SizeClass::fixed(252.0, 28.0))
                .child(
                    div()
                        .node_id(Id::str("label"))
                        .size(SizeClass::fixed(180.0, 28.0))
                        .min_width(0.0),
                )
                .child(
                    div()
                        .node_id(Id::str("shortcut"))
                        .size(SizeClass::fixed(120.0, 28.0)),
                ),
        );
        let root = tree.root().expect("root");
        let shortcut = tree.find_by_id(Id::str("shortcut")).unwrap();
        tree.node_mut(shortcut)
            .expect("shortcut")
            .element
            .layout
            .flex_shrink = Some(0.0);
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut tree, root, Constraints::loose(Size::new(252.0, 28.0)));
        assert_eq!(page_rect(&tree, shortcut).size.w, 120.0);
        assert_eq!(
            page_rect(&tree, tree.find_by_id(Id::str("label")).unwrap())
                .size
                .w,
            132.0
        );
    }

    #[test]
    fn a_stack_puts_every_layer_in_one_grid_cell() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Stack)
                .size(SizeClass::fixed(200.0, 100.0))
                .child(
                    Decl::container(Id::str("wide"), NodeKind::Box)
                        .size(SizeClass::fixed(120.0, 20.0)),
                )
                .child(
                    Decl::container(Id::str("tall"), NodeKind::Box)
                        .size(SizeClass::fixed(40.0, 50.0)),
                ),
        );
        assert_eq!(rect(&tree, "wide").origin, Point::ZERO);
        assert_eq!(rect(&tree, "tall").origin, Point::ZERO);
    }

    #[test]
    fn a_filling_child_of_a_stack_takes_the_content_box() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Stack)
                .size(SizeClass::fixed(200.0, 100.0))
                .padding(Insets::all(10.0))
                .child(
                    Decl::container(Id::str("layer"), NodeKind::Box).size(SizeClass {
                        width: crate::layout::AxisSize::fill(0.0, 0.0),
                        height: crate::layout::AxisSize::fill(0.0, 0.0),
                        ..SizeClass::hug(0.0, 0.0)
                    }),
                ),
        );
        assert_eq!(rect(&tree, "layer").origin, Point::new(10.0, 10.0));
        assert_eq!(rect(&tree, "layer").size, Size::new(200.0, 100.0));
    }

    #[test]
    fn a_border_reserves_space_around_the_content_box() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Column)
                .size(SizeClass::fixed(200.0, 200.0))
                .border_space(Insets::all(4.0))
                .padding(Insets::all(6.0))
                .child(
                    Decl::container(Id::str("child"), NodeKind::Box)
                        .size(SizeClass::fixed(40.0, 20.0)),
                ),
        );
        // 200 content + 2 × (4 border + 6 padding).
        assert_eq!(rect(&tree, "root").size, Size::new(220.0, 220.0));
        assert_eq!(rect(&tree, "child").origin, Point::new(10.0, 10.0));
    }

    #[test]
    fn a_percentage_padding_resolves_against_the_parents_width() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Column)
                .size(SizeClass::fixed(200.0, 200.0))
                .child(
                    Decl::container(Id::str("child"), NodeKind::Box)
                        .size(SizeClass::fixed(40.0, 20.0))
                        // CSS resolves every padding percentage, top and bottom too,
                        // against the containing block's width.
                        .padding(LenInsets::new(
                            Len::Pct(10.0),
                            Len::Pct(10.0),
                            Len::Pct(10.0),
                            Len::Pct(10.0),
                        )),
                ),
        );
        // 10% of the parent's 200 px content width is 20 px on each side.
        assert_eq!(rect(&tree, "child").size, Size::new(80.0, 60.0));
        let inset = tree
            .get(tree.find_by_id(Id::str("child")).expect("child"))
            .expect("child")
            .used_inset;
        assert_eq!(inset, Insets::all(20.0));
    }

    #[test]
    fn a_percentage_margin_resolves_against_the_parents_width() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Column)
                .size(SizeClass::fixed(200.0, 200.0))
                .child(
                    Decl::container(Id::str("child"), NodeKind::Box)
                        .size(SizeClass::fixed(40.0, 20.0))
                        .margin(LenInsets::new(
                            Len::Pct(10.0),
                            Len::Px(0.0),
                            Len::Px(0.0),
                            Len::Px(0.0),
                        )),
                ),
        );
        // A 10% left margin is 20 px against the parent's 200 px content width.
        assert_eq!(rect(&tree, "child").origin, Point::new(20.0, 0.0));
    }

    #[test]
    fn a_switchable_row_stacks_when_a_child_is_taller_than_the_limit() {
        let alt = Insets {
            top: 5.0,
            ..Insets::ZERO
        };
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Row)
                .size(SizeClass::fixed(200.0, 200.0))
                .switch_axis(AxisSwitch {
                    max_cross: Some(30.0),
                })
                .child(
                    Decl::container(Id::str("a"), NodeKind::Box)
                        .size(SizeClass::fixed(40.0, 40.0))
                        .margin(Insets::all(1.0))
                        .margin_alt(alt),
                )
                .child(
                    Decl::container(Id::str("b"), NodeKind::Box)
                        .size(SizeClass::fixed(60.0, 40.0))
                        .margin(Insets::all(1.0))
                        .margin_alt(alt),
                ),
        );
        // Both children are taller than the 30 px cross limit, so the row becomes a
        // column and each reads its alternate top margin.
        assert_eq!(rect(&tree, "a").origin, Point::new(0.0, 5.0));
        assert_eq!(rect(&tree, "b").origin, Point::new(0.0, 50.0));
        let root = tree.get(tree.find_by_id(Id::str("root")).expect("root"));
        assert!(
            root.expect("root").flow_vertical,
            "the row reports stacking"
        );
    }

    #[test]
    fn a_switchable_row_stacks_when_the_line_is_too_wide() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Row)
                .size(SizeClass::fixed(100.0, 100.0))
                .switch_axis(AxisSwitch { max_cross: None })
                .child(
                    Decl::container(Id::str("a"), NodeKind::Box).size(SizeClass::fixed(60.0, 10.0)),
                )
                .child(
                    Decl::container(Id::str("b"), NodeKind::Box).size(SizeClass::fixed(60.0, 10.0)),
                ),
        );
        // 60 + 60 does not fit the 100 px content box, so the pair stacks.
        assert_eq!(rect(&tree, "a").origin, Point::ZERO);
        assert_eq!(rect(&tree, "b").origin, Point::new(0.0, 10.0));
    }

    #[test]
    fn a_repeat_group_lays_out_every_inner_track() {
        let tree = solve(
            Decl::container(Id::str("root"), NodeKind::Grid)
                .size(SizeClass::fixed(200.0, 20.0))
                .tracks(crate::layout::TrackList {
                    cols: vec![Track::Repeat(
                        Repeat::Count(2),
                        vec![Track::Fixed(30.0), Track::Fixed(50.0)],
                    )],
                    rows: vec![Track::Fixed(10.0)],
                    auto_flow: AutoFlow::Row,
                })
                .child(
                    Decl::container(Id::str("a"), NodeKind::Box)
                        .size(SizeClass::fixed(10.0, 10.0))
                        .grid_area(0, 0, 1, 1),
                )
                .child(
                    Decl::container(Id::str("b"), NodeKind::Box)
                        .size(SizeClass::fixed(10.0, 10.0))
                        .grid_area(0, 1, 1, 1),
                )
                .child(
                    Decl::container(Id::str("c"), NodeKind::Box)
                        .size(SizeClass::fixed(10.0, 10.0))
                        .grid_area(0, 2, 1, 1),
                )
                .child(
                    Decl::container(Id::str("d"), NodeKind::Box)
                        .size(SizeClass::fixed(10.0, 10.0))
                        .grid_area(0, 3, 1, 1),
                ),
        );
        // `repeat(2, [30, 50])` produces four tracks: 30, 50, 30, 50.
        assert_eq!(rect(&tree, "a").origin.x, 0.0);
        assert_eq!(rect(&tree, "b").origin.x, 30.0);
        assert_eq!(rect(&tree, "c").origin.x, 80.0);
        assert_eq!(rect(&tree, "d").origin.x, 110.0);
    }
}
