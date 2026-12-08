//! The node store the layout engine reads and writes.
//!
//! The engine is an algorithm over a store of nodes, not over one retained tree.
//! A store exposes each node as its declared facts plus its computed geometry;
//! `Tree` and the template reconciler are the two stores during the migration.

use crate::content::RuntimeContent as Content;
use crate::foundation::geom::{Insets, Point, Rect, Size};
use crate::foundation::id::{Id, NodeId};
use crate::layout::{
    AxisSwitch, BoxModel, Clip, Flow, Grow, JustifyContent, LastMeasure, OverlayAlign, Placement,
    PlatformPanel, Position, SizeClass, TrackList,
};
use crate::text::InlineLayout;
use crate::tree::element::Layout;
use crate::tree::reconcile::Reconciler;
use crate::tree::{ContainerParams, GridItem, ModalTarget, NodeData, NodeKind, Tree};

/// The layout-facing facts of one node, copied out of the store's payload.
///
/// The algorithm reads this instead of a payload enum: a content leaf and a container
/// differ only in whether [`NodeView::content`] is set and in the values here. Everything
/// is owned, so a snapshot stays valid while the engine mutates the store.
#[derive(Clone)]
pub struct LayoutInput {
    pub flow: Flow,
    pub size_class: SizeClass,
    pub style_grow_x: Grow,
    pub style_grow_y: Grow,
    pub flex_basis: Option<crate::layout::Len>,
    pub flex_shrink: Option<f32>,
    pub aspect_ratio: Option<f32>,
    pub declared_size: SizeClass,
    pub box_model: BoxModel,
    pub grid: GridItem,
    pub placement: Placement,
    pub row_gap: f32,
    pub column_gap: f32,
    pub justify_content: JustifyContent,
    pub switch_axis: Option<AxisSwitch>,
    pub cross_align: f32,
    pub cross_pos: f32,
    pub cross_baseline: bool,
    pub stack_align: (OverlayAlign, OverlayAlign),
    pub clip: Clip,
    pub scroll: Point,
    pub scroll_elastic: bool,
    pub modal: Option<ModalTarget>,
    pub modal_host: bool,
}

impl LayoutInput {
    fn new(
        flow: Flow,
        size_class: SizeClass,
        declared_size: SizeClass,
        box_model: BoxModel,
        grid: GridItem,
        placement: Placement,
        params: Option<&ContainerParams>,
    ) -> Self {
        let mut input = Self {
            flow,
            size_class,
            style_grow_x: Grow::No,
            style_grow_y: Grow::No,
            flex_basis: None,
            flex_shrink: None,
            aspect_ratio: None,
            declared_size,
            box_model,
            grid,
            placement,
            row_gap: 0.0,
            column_gap: 0.0,
            justify_content: JustifyContent::Normal,
            switch_axis: None,
            // ContainerParams' own default; a leaf never reads it.
            cross_align: 1.0,
            cross_pos: 0.0,
            cross_baseline: false,
            stack_align: (OverlayAlign::Start, OverlayAlign::Start),
            clip: Clip::VISIBLE,
            scroll: Point::ZERO,
            scroll_elastic: false,
            modal: None,
            modal_host: false,
        };
        if let Some(params) = params {
            input.row_gap = params.gap;
            input.column_gap = params.gap;
            input.switch_axis = params.switch_axis;
            input.cross_align = params.cross_align;
            input.cross_pos = params.cross_pos;
            input.cross_baseline = params.cross_baseline;
            input.stack_align = params.stack_align;
            input.clip = params.clip;
            input.scroll = Point::new(params.scroll_x, params.scroll_y);
            input.scroll_elastic = params.scroll_elastic;
            input.modal = params.modal;
            input.modal_host = params.modal_host;
        }
        input
    }

    /// Build the input from an element's declared layout group.
    pub(crate) fn from_layout(layout: &Layout) -> Self {
        Self {
            flow: layout.flow,
            size_class: layout.size_class.clone(),
            style_grow_x: layout.style_grow_x,
            style_grow_y: layout.style_grow_y,
            flex_basis: layout.flex_basis.clone(),
            flex_shrink: layout.flex_shrink,
            aspect_ratio: layout.aspect_ratio,
            declared_size: layout.size_class.clone(),
            box_model: layout.box_model.clone(),
            grid: layout.grid,
            placement: layout.placement.clone(),
            row_gap: layout.row_gap,
            column_gap: layout.column_gap,
            justify_content: layout.justify_content,
            switch_axis: layout.switch_axis,
            cross_align: layout.cross_align,
            cross_pos: layout.cross_pos,
            cross_baseline: layout.cross_baseline,
            stack_align: layout.stack_align,
            clip: layout.clip,
            scroll: layout.scroll,
            scroll_elastic: layout.scroll_elastic,
            modal: None,
            modal_host: false,
        }
    }
}

/// The flow a node takes in its parent. Text and math are content, not flow.
fn flow_of(kind: NodeKind) -> Flow {
    match kind {
        NodeKind::Row => Flow::Row,
        NodeKind::Column => Flow::Column,
        NodeKind::Stack => Flow::Stack,
        NodeKind::Overlay => Flow::Overlay,
        NodeKind::Grid => Flow::Grid,
        NodeKind::Box | NodeKind::Text | NodeKind::Math => Flow::Box,
    }
}

/// One node's declared facts and computed geometry, as a read view.
///
/// Scalars are copied, so a view is cheap to build and keeps the store
/// borrowed only through its references.
#[derive(Clone)]
pub struct NodeView<'a> {
    pub parent: Option<NodeId>,
    pub layout: LayoutInput,
    /// The grid template, when this node is a grid; borrowed because it is not cheap to
    /// copy and only the grid passes need it.
    pub tracks: Option<&'a TrackList>,
    /// The title a window panel carries, when this node is presented as one.
    pub window_title: Option<&'a str>,
    /// The leaf's content; `None` for a container.
    pub content: Option<&'a dyn Content>,
    pub rect: Rect,
    /// Padding plus border the last pass resolved.
    pub used_inset: Insets,
    pub min_content: Size,
    pub max_content: Size,
    pub scroll_extent: Option<Size>,
    pub flow_vertical: bool,
    pub baseline: f32,
    pub last_measure: Option<LastMeasure>,
    pub dirty: bool,
    pub local_offset: Point,
    pub offset: Point,
    pub presence_offset: Point,
    pub paint_shift: Point,
    pub mask: Rect,
    pub focus_mask: Rect,
}

impl<'a> NodeView<'a> {
    /// The rect as drawn and hit tested, with every paint-time displacement folded in.
    pub fn visual_rect(&self) -> Rect {
        self.rect
            .translate(self.offset + self.presence_offset + self.paint_shift)
    }

    /// The declared size class after the content's own line-box adjustment.
    pub fn size_class(&self) -> SizeClass {
        let mut size_class = match self.content {
            Some(content) => content.size_class(self.layout.size_class.clone()),
            None => self.layout.size_class.clone(),
        };
        if self.layout.style_grow_x != Grow::No {
            size_class.grow_x = self.layout.style_grow_x;
        }
        if self.layout.style_grow_y != Grow::No {
            size_class.grow_y = self.layout.style_grow_y;
        }
        size_class
    }

    /// Lines the content laid out last, for placement and paint.
    pub fn inline(&self) -> Option<&'a InlineLayout> {
        self.content
            .and_then(|content| content.inline_layout())
            .map(|lines| &**lines)
    }

    /// The width those lines stand in, resolved against the box layout gave this node.
    pub fn wrap_width(&self) -> f32 {
        crate::content::resolve_wrap_width(
            self.content.and_then(|content| content.wrap_width()),
            self.rect.size.w,
            self.used_inset,
        )
    }
}

/// One node as a layout writer sees it: geometry is mutable, declarations are not.
pub struct NodeViewMut<'a> {
    pub parent: Option<NodeId>,
    pub layout: LayoutInput,
    pub content: Option<&'a mut dyn Content>,
    pub rect: &'a mut Rect,
    pub used_inset: &'a mut Insets,
    pub min_content: &'a mut Size,
    pub max_content: &'a mut Size,
    pub scroll_extent: &'a mut Option<Size>,
    pub flow_vertical: &'a mut bool,
    pub baseline: &'a mut f32,
    pub last_measure: &'a mut Option<LastMeasure>,
    pub dirty: &'a mut bool,
    pub local_offset: Point,
    pub offset: &'a mut Point,
    pub presence_offset: Point,
    pub paint_shift: Point,
    pub mask: &'a mut Rect,
    pub focus_mask: &'a mut Rect,
}

impl NodeViewMut<'_> {
    /// The rect as drawn and hit tested, with every paint-time displacement folded in.
    pub fn visual_rect(&self) -> Rect {
        self.rect
            .translate(*self.offset + self.presence_offset + self.paint_shift)
    }
}

/// Placement facts that do not require owning or cloning a layout declaration.
#[derive(Clone, Copy)]
pub struct GeometryView {
    pub dirty: bool,
    pub parent: Option<NodeId>,
    pub rect: Rect,
    pub used_inset: Insets,
    pub scroll_extent: Option<Size>,
    pub scroll: Point,
    pub scroll_elastic: bool,
    pub clip: Clip,
    pub detached: bool,
    pub lifted: bool,
    pub local_offset: Point,
    pub offset: Point,
    pub presence_offset: Point,
    pub paint_shift: Point,
}

impl GeometryView {
    pub fn visual_rect(self) -> Rect {
        self.rect
            .translate(self.offset + self.presence_offset + self.paint_shift)
    }
}

/// The node store the layout engine solves against.
pub trait LayoutStore {
    #[doc(hidden)]
    fn virtual_extent(&self, _id: NodeId) -> Option<Size> {
        None
    }
    #[doc(hidden)]
    fn virtual_slot(&self, _id: NodeId) -> Option<Rect> {
        None
    }
    #[doc(hidden)]
    fn virtual_natural_height(&self, _id: NodeId) -> bool {
        false
    }
    #[doc(hidden)]
    fn set_subtree_layout_clean(&mut self, _id: NodeId) {}
    /// Stable store lifetime; stores without an identity use solve-local caches.
    #[doc(hidden)]
    fn layout_identity(&self) -> Option<std::rc::Weak<()>> {
        None
    }
    /// Monotonic layout-input revision for stores that can prove a clean bind.
    #[doc(hidden)]
    fn layout_revision(&self) -> Option<u64> {
        None
    }

    fn root(&self) -> Option<NodeId>;
    fn view(&self, id: NodeId) -> Option<NodeView<'_>>;
    /// Custom stores can override this to avoid materializing declaration inputs.
    fn geometry(&self, id: NodeId) -> Option<GeometryView> {
        let view = self.view(id)?;
        Some(GeometryView {
            dirty: view.dirty,
            parent: view.parent,
            rect: view.rect,
            used_inset: view.used_inset,
            scroll_extent: view.scroll_extent,
            scroll: view.layout.scroll,
            scroll_elastic: view.layout.scroll_elastic,
            clip: view.layout.clip,
            detached: view.layout.modal.is_some() || view.layout.placement.overlay.is_some(),
            lifted: view.layout.placement.lift,
            local_offset: view.local_offset,
            offset: view.offset,
            presence_offset: view.presence_offset,
            paint_shift: view.paint_shift,
        })
    }
    fn relative_offset(&self, id: NodeId, containing_block: Size) -> Point {
        self.view(id).map_or(Point::ZERO, |view| {
            if view.layout.placement.position == Position::Relative {
                crate::layout::geometry::relative_shift(
                    &view.layout.placement.inset,
                    containing_block,
                )
            } else {
                Point::ZERO
            }
        })
    }
    fn set_geometry_rect(&mut self, id: NodeId, rectangle: Rect) {
        if let Some(view) = self.view_mut(id) {
            *view.rect = rectangle;
        }
    }
    fn set_geometry_offset(&mut self, id: NodeId, offset: Point) {
        if let Some(view) = self.view_mut(id) {
            *view.offset = offset;
        }
    }
    fn set_geometry_masks(&mut self, id: NodeId, mask: Rect, focus: Rect) {
        if let Some(view) = self.view_mut(id) {
            *view.mask = mask;
            *view.focus_mask = focus;
        }
    }
    /// Collect children once when a walk will mutate the store.
    fn layout_children(&self, parent: NodeId) -> smallvec::SmallVec<[NodeId; 8]> {
        (0..self.child_count(parent))
            .filter_map(|index| self.child_at(parent, index))
            .collect()
    }
    fn logical_parent(&self, id: NodeId) -> Option<NodeId> {
        self.view(id)?.parent
    }
    fn view_mut(&mut self, id: NodeId) -> Option<NodeViewMut<'_>>;
    fn set_clip_viewport(&mut self, _id: NodeId, _viewport: Rect) {}
    fn child_count(&self, parent: NodeId) -> usize;
    fn child_at(&self, parent: NodeId, index: usize) -> Option<NodeId>;
    fn find_by_id(&self, id: Id) -> Option<NodeId>;
    fn set_layout_clean(&mut self);

    #[doc(hidden)]
    fn layout_promoted<M: super::TextMeasure>(
        &mut self,
        _engine: &mut crate::layout::taffy::TaffyLayout<M>,
        _viewport: Rect,
    ) where
        Self: Sized,
    {
    }

    /// Move a leaf's content out of the store so the host can measure its children.
    ///
    /// The content measures itself while the store is borrowed mutably by the host;
    /// the engine puts it back with [`LayoutStore::put_content`].
    fn take_content(&mut self, id: NodeId) -> Option<Box<dyn Content>>;
    fn put_content(&mut self, id: NodeId, content: Box<dyn Content>);

    /// Write the scroll offsets layout clamped, so paint and hit read the same values.
    fn set_scroll(&mut self, id: NodeId, scroll: Point);

    fn panel_surfaces(&self) -> bool {
        false
    }

    fn output_bounds(&self) -> Option<Rect> {
        None
    }

    fn clear_platform_panels(&mut self) {}

    fn record_platform_panel(&mut self, _panel: PlatformPanel) {}

    fn platform_panels(&self) -> &[PlatformPanel] {
        &[]
    }

    fn panel_surface_refused(&self, _node: NodeId) -> bool {
        false
    }

    /// A floating node takes no slot in its parent's flow and paints above it.
    fn floats(&self, id: NodeId) -> bool {
        self.view(id)
            .is_some_and(|node| node.layout.flow == Flow::Overlay || node.layout.modal.is_some())
    }

    /// The positioning scheme takes this node out of the flow.
    fn out_of_flow(&self, id: NodeId) -> bool {
        self.view(id).is_some_and(|node| {
            matches!(
                node.layout.placement.position,
                Position::Absolute | Position::Fixed
            )
        })
    }
}

impl LayoutStore for Tree {
    fn geometry(&self, id: NodeId) -> Option<GeometryView> {
        let node = self.get(id)?;
        let parameters = node.data.params();
        Some(GeometryView {
            dirty: node.dirty,
            parent: node.parent,
            rect: node.rect,
            used_inset: node.used_inset,
            scroll_extent: node.scroll_extent,
            scroll: parameters.map_or(Point::ZERO, |parameters| {
                Point::new(parameters.scroll_x, parameters.scroll_y)
            }),
            scroll_elastic: parameters.is_some_and(|parameters| parameters.scroll_elastic),
            clip: parameters.map_or(Clip::VISIBLE, |parameters| parameters.clip),
            detached: parameters.is_some_and(|parameters| parameters.modal.is_some())
                || node.placement.overlay.is_some(),
            lifted: node.placement.lift,
            local_offset: node.local_offset,
            offset: node.offset,
            presence_offset: node.presence_offset,
            paint_shift: node.paint_shift,
        })
    }

    fn relative_offset(&self, id: NodeId, containing_block: Size) -> Point {
        self.get(id).map_or(Point::ZERO, |node| {
            if node.placement.position == Position::Relative {
                crate::layout::geometry::relative_shift(&node.placement.inset, containing_block)
            } else {
                Point::ZERO
            }
        })
    }

    fn set_geometry_rect(&mut self, id: NodeId, rectangle: Rect) {
        if let Some(node) = self.get_mut(id) {
            node.rect = rectangle;
        }
    }

    fn set_geometry_offset(&mut self, id: NodeId, offset: Point) {
        if let Some(node) = self.get_mut(id) {
            node.offset = offset;
        }
    }

    fn set_geometry_masks(&mut self, id: NodeId, mask: Rect, focus: Rect) {
        if let Some(node) = self.get_mut(id) {
            node.mask = mask;
            node.focus_mask = focus;
        }
    }

    fn layout_children(&self, parent: NodeId) -> smallvec::SmallVec<[NodeId; 8]> {
        self.children_of(Some(parent)).iter().copied().collect()
    }

    fn layout_identity(&self) -> Option<std::rc::Weak<()>> {
        Some(std::rc::Rc::downgrade(&self.layout_identity))
    }

    fn root(&self) -> Option<NodeId> {
        Tree::root(self)
    }

    fn view(&self, id: NodeId) -> Option<NodeView<'_>> {
        let node = self.get(id)?;
        let params = node.data.params();
        Some(NodeView {
            parent: node.parent,
            layout: LayoutInput::new(
                flow_of(node.kind),
                node.size_class.clone(),
                node.declared_size.clone(),
                node.box_model.clone(),
                node.grid,
                node.placement.clone(),
                params,
            ),
            tracks: params.and_then(|params| params.tracks.as_deref()),
            window_title: params.and_then(|params| params.window_title.as_deref()),
            content: match &node.data {
                NodeData::Container(_) => None,
                data => Some(data as &dyn Content),
            },
            rect: node.rect,
            used_inset: node.used_inset,
            min_content: node.min_content,
            max_content: node.max_content,
            scroll_extent: node.scroll_extent,
            flow_vertical: node.flow_vertical,
            baseline: node.baseline,
            last_measure: node.last_measure,
            dirty: node.dirty,
            local_offset: node.local_offset,
            offset: node.offset,
            presence_offset: node.presence_offset,
            paint_shift: node.paint_shift,
            mask: node.mask,
            focus_mask: node.focus_mask,
        })
    }

    fn view_mut(&mut self, id: NodeId) -> Option<NodeViewMut<'_>> {
        let node = self.get_mut(id)?;
        let (size_class, declared_size, box_model, grid) = (
            node.size_class.clone(),
            node.declared_size.clone(),
            node.box_model.clone(),
            node.grid,
        );
        let placement = node.placement.clone();
        let (content, params): (Option<&mut dyn Content>, Option<&ContainerParams>) =
            match &mut node.data {
                NodeData::Container(params) => (None, Some(params)),
                data => (Some(data as &mut dyn Content), None),
            };
        let layout = LayoutInput::new(
            flow_of(node.kind),
            size_class,
            declared_size,
            box_model,
            grid,
            placement,
            params,
        );
        Some(NodeViewMut {
            parent: node.parent,
            layout,
            content,
            rect: &mut node.rect,
            used_inset: &mut node.used_inset,
            min_content: &mut node.min_content,
            max_content: &mut node.max_content,
            scroll_extent: &mut node.scroll_extent,
            flow_vertical: &mut node.flow_vertical,
            baseline: &mut node.baseline,
            last_measure: &mut node.last_measure,
            dirty: &mut node.dirty,
            local_offset: node.local_offset,
            offset: &mut node.offset,
            presence_offset: node.presence_offset,
            paint_shift: node.paint_shift,
            mask: &mut node.mask,
            focus_mask: &mut node.focus_mask,
        })
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.children_of(Some(parent)).len()
    }

    fn child_at(&self, parent: NodeId, index: usize) -> Option<NodeId> {
        Tree::child_at(self, Some(parent), index)
    }

    fn find_by_id(&self, id: Id) -> Option<NodeId> {
        Tree::find_by_id(self, id)
    }

    fn set_layout_clean(&mut self) {
        Tree::set_layout_clean(self)
    }

    fn take_content(&mut self, id: NodeId) -> Option<Box<dyn Content>> {
        let node = self.get_mut(id)?;
        match &mut node.data {
            NodeData::Container(_) => None,
            data => {
                let taken =
                    std::mem::replace(data, NodeData::Container(ContainerParams::default()));
                Some(Box::new(taken))
            }
        }
    }

    fn put_content(&mut self, id: NodeId, content: Box<dyn Content>) {
        let Some(node) = self.get_mut(id) else {
            return;
        };
        // Only this store's own payload is ever taken, so anything else is a caller bug.
        if let Ok(data) = content.into_any().downcast::<NodeData>() {
            node.data = *data;
        }
    }

    fn set_scroll(&mut self, id: NodeId, scroll: Point) {
        if let Some(params) = self.get_mut(id).and_then(|node| node.data.params_mut()) {
            params.scroll_x = scroll.x;
            params.scroll_y = scroll.y;
        }
    }

    fn panel_surfaces(&self) -> bool {
        Tree::panel_surfaces(self)
    }

    fn output_bounds(&self) -> Option<Rect> {
        Tree::output_bounds(self)
    }

    fn clear_platform_panels(&mut self) {
        Tree::clear_platform_panels(self)
    }

    fn record_platform_panel(&mut self, panel: PlatformPanel) {
        Tree::record_platform_panel(self, panel)
    }

    fn platform_panels(&self) -> &[PlatformPanel] {
        Tree::platform_panels(self)
    }

    fn panel_surface_refused(&self, node: NodeId) -> bool {
        Tree::panel_surface_refused(self, node)
    }
}

impl LayoutStore for Reconciler {
    fn virtual_extent(&self, id: NodeId) -> Option<Size> {
        match self.node(id)?.element.virtual_layout {
            Some(crate::view::lazy::VirtualLayout::Extent(size)) => Some(size),
            _ => None,
        }
    }
    fn virtual_slot(&self, id: NodeId) -> Option<Rect> {
        match self.node(id)?.element.virtual_layout {
            Some(
                crate::view::lazy::VirtualLayout::Slot(_, rectangle)
                | crate::view::lazy::VirtualLayout::MeasuredSlot(_, rectangle),
            ) => Some(rectangle),
            _ => None,
        }
    }
    fn virtual_natural_height(&self, id: NodeId) -> bool {
        matches!(
            self.node(id).and_then(|node| node.element.virtual_layout),
            Some(crate::view::lazy::VirtualLayout::MeasuredSlot(..))
        )
    }
    fn set_subtree_layout_clean(&mut self, id: NodeId) {
        let mut pending = vec![id];
        while let Some(current) = pending.pop() {
            if let Some(node) = self.node_mut(current) {
                node.element.state.layout.dirty = false;
                pending.extend(node.children.iter().copied());
            }
        }
    }
    fn geometry(&self, id: NodeId) -> Option<GeometryView> {
        let node = self.node(id)?;
        let state = &node.element.state;
        let layout = &node.element.layout;
        Some(GeometryView {
            dirty: state.layout.dirty,
            parent: self.visual_parent(id),
            rect: state.layout.border_box,
            used_inset: state.layout.used_inset,
            scroll_extent: state.layout.scroll_extent,
            scroll: layout.scroll,
            scroll_elastic: layout.scroll_elastic,
            clip: layout.clip,
            detached: layout.placement.overlay.is_some(),
            lifted: layout.placement.lift,
            local_offset: state.offsets.local,
            offset: state.offsets.folded,
            presence_offset: state.offsets.presence,
            paint_shift: state.offsets.owed,
        })
    }

    fn relative_offset(&self, id: NodeId, containing_block: Size) -> Point {
        self.node(id).map_or(Point::ZERO, |node| {
            let placement = &node.element.layout.placement;
            if placement.position == Position::Relative {
                crate::layout::geometry::relative_shift(
                    node.element
                        .state
                        .layout_anim
                        .displayed_inset(&placement.inset),
                    containing_block,
                )
            } else {
                Point::ZERO
            }
        })
    }

    fn set_geometry_rect(&mut self, id: NodeId, rectangle: Rect) {
        if let Some(node) = self.node_mut(id) {
            node.element.state.layout.border_box = rectangle;
        }
    }

    fn set_geometry_offset(&mut self, id: NodeId, offset: Point) {
        if let Some(node) = self.node_mut(id) {
            node.element.state.offsets.folded = offset;
        }
    }

    fn set_geometry_masks(&mut self, id: NodeId, mask: Rect, focus: Rect) {
        if let Some(node) = self.node_mut(id) {
            node.element.state.clip.mask = mask;
            node.element.state.clip.focus = focus;
        }
    }

    fn layout_children(&self, parent: NodeId) -> smallvec::SmallVec<[NodeId; 8]> {
        self.node(parent)
            .map(|node| {
                node.children
                    .iter()
                    .copied()
                    .filter(|child| !self.is_promoted(*child))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn logical_parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.parent
    }

    fn layout_identity(&self) -> Option<std::rc::Weak<()>> {
        Some(Reconciler::layout_identity(self))
    }
    fn layout_revision(&self) -> Option<u64> {
        Some(Reconciler::layout_revision(self))
    }

    fn layout_promoted<M: super::TextMeasure>(
        &mut self,
        engine: &mut crate::layout::taffy::TaffyLayout<M>,
        viewport: Rect,
    ) {
        self.layout_popups(engine, viewport);
    }
    fn panel_surfaces(&self) -> bool {
        self.panel_surfaces()
    }
    fn output_bounds(&self) -> Option<Rect> {
        self.output_bounds()
    }
    fn clear_platform_panels(&mut self) {
        self.clear_platform_panels()
    }
    fn record_platform_panel(&mut self, panel: PlatformPanel) {
        self.record_platform_panel(panel)
    }
    fn platform_panels(&self) -> &[PlatformPanel] {
        self.platform_panels()
    }
    fn panel_surface_refused(&self, node: NodeId) -> bool {
        self.panel_surface_refused(node)
    }
    fn set_clip_viewport(&mut self, id: NodeId, viewport: Rect) {
        if let Some(node) = self.node_mut(id) {
            node.element.state.layout.has_box = true;
            node.element.state.clip.viewport = viewport;
        }
    }
    fn root(&self) -> Option<NodeId> {
        Reconciler::root(self)
    }

    fn view(&self, id: NodeId) -> Option<NodeView<'_>> {
        let node = self.node(id)?;
        let element = &node.element;
        let state = &element.state;
        let mut layout = LayoutInput::from_layout(&element.layout);
        state.layout_anim.apply(&mut layout);
        Some(NodeView {
            parent: self.visual_parent(id),
            layout,
            tracks: element.layout.tracks.as_deref(),
            window_title: None,
            content: element.content.as_deref(),
            rect: state.layout.border_box,
            used_inset: state.layout.used_inset,
            min_content: state.layout.intrinsic.min,
            max_content: state.layout.intrinsic.max,
            scroll_extent: state.layout.scroll_extent,
            flow_vertical: state.layout.cross_stacked,
            baseline: state.layout.baseline,
            last_measure: state.layout.last_measure,
            dirty: state.layout.dirty,
            local_offset: state.offsets.local,
            offset: state.offsets.folded,
            presence_offset: state.offsets.presence,
            paint_shift: state.offsets.owed,
            mask: state.clip.mask,
            focus_mask: state.clip.focus,
        })
    }

    fn view_mut(&mut self, id: NodeId) -> Option<NodeViewMut<'_>> {
        let parent = self.visual_parent(id);
        let node = self.node_mut(id)?;
        let mut layout = LayoutInput::from_layout(&node.element.layout);
        node.element.state.layout_anim.apply(&mut layout);
        let content = node.element.content.as_deref_mut();
        let state = &mut node.element.state;
        Some(NodeViewMut {
            parent,
            layout,
            content,
            rect: &mut state.layout.border_box,
            used_inset: &mut state.layout.used_inset,
            min_content: &mut state.layout.intrinsic.min,
            max_content: &mut state.layout.intrinsic.max,
            scroll_extent: &mut state.layout.scroll_extent,
            flow_vertical: &mut state.layout.cross_stacked,
            baseline: &mut state.layout.baseline,
            last_measure: &mut state.layout.last_measure,
            dirty: &mut state.layout.dirty,
            local_offset: state.offsets.local,
            offset: &mut state.offsets.folded,
            presence_offset: state.offsets.presence,
            paint_shift: state.offsets.owed,
            mask: &mut state.clip.mask,
            focus_mask: &mut state.clip.focus,
        })
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.node(parent).map_or(0, |node| {
            node.children
                .iter()
                .filter(|child| !self.is_promoted(**child))
                .count()
        })
    }

    fn child_at(&self, parent: NodeId, index: usize) -> Option<NodeId> {
        self.node(parent).and_then(|node| {
            node.children
                .iter()
                .filter(|child| !self.is_promoted(**child))
                .nth(index)
                .copied()
        })
    }

    fn find_by_id(&self, id: Id) -> Option<NodeId> {
        // An author `node_id` names the node too: scroll memory and focus requests use it.
        self.find_node_by_id(id)
    }

    fn set_layout_clean(&mut self) {
        for node in self.arena_mut().iter_mut() {
            node.element.state.layout.dirty = false;
        }
        self.mark_layout_clean();
    }

    fn take_content(&mut self, id: NodeId) -> Option<Box<dyn Content>> {
        self.node_mut(id)?.element.content.take()
    }

    fn put_content(&mut self, id: NodeId, content: Box<dyn Content>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        node.element.content = Some(content);
    }

    fn set_scroll(&mut self, id: NodeId, scroll: Point) {
        if let Some(node) = self.node_mut(id) {
            node.element.layout.scroll = scroll;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{ParentElement, Styled};
    use std::sync::Arc;

    use super::*;
    use crate::cx::Cx;
    use crate::foundation::geom::{Color, Insets, Point, Rect};
    use crate::layout::engine::{BuiltinLayout, MonospaceMeasure};
    use crate::layout::{Constraints, LayoutEngine};
    use crate::reactive::anim::{AnimSpec, AnimStore, Easing};
    use crate::render::paint::PaintProperty;
    use crate::tree::element::{Div, div, text};

    fn with_cx<R>(f: impl FnOnce(&mut Cx<'_>) -> R) -> R {
        let mut store = AnimStore::new();
        let mut cx = Cx::new(&mut store, 0, 400, 300, 0.0, 0.0, 1.0, None);
        f(&mut cx)
    }

    fn sample(body: &str) -> Div {
        div()
            .cross_align(0.0)
            .padding(Insets::all(10.0))
            .child(div().size(SizeClass::fixed(80.0, 20.0)))
            .child(text(body).color(Color::BLACK))
    }

    fn solve(reconciler: &mut Reconciler) -> NodeId {
        let root = reconciler.root().expect("root");
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        root
    }

    /// The engine reads a template tree through the store and writes the geometry
    /// back into each node's runtime, not into a parallel tree.
    #[test]
    fn the_engine_solves_a_template_tree_into_its_runtime() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(sample("hello"), cx);
            let root = solve(&mut reconciler);
            let children = reconciler.node(root).expect("root").children.clone();

            let first = reconciler.node(children[0]).expect("box");
            assert_eq!(
                first.element.state.layout.border_box.origin,
                Point::new(10.0, 10.0)
            );
            assert_eq!(
                first.element.state.layout.border_box.size,
                Size::new(80.0, 20.0)
            );
            assert!(!first.element.state.layout.dirty);

            let label = reconciler.node(children[1]).expect("label");
            assert_eq!(label.element.state.layout.border_box.origin.x, 10.0);
            assert_eq!(
                label.element.state.layout.border_box.origin.y, 30.0,
                "the second child sits below the first"
            );
            assert!(
                label
                    .element
                    .content
                    .as_deref()
                    .and_then(|content| content.inline_layout())
                    .is_some(),
                "the placed text carries the lines the painter draws"
            );

            let root_size = reconciler
                .node(root)
                .expect("root")
                .element
                .state
                .layout
                .border_box
                .size;
            assert_eq!(
                root_size,
                Size::new(400.0, 300.0),
                "an unbounded root fills the offered space, as it does on Tree"
            );

            let unchanged = reconciler.render_with_stats(sample("hello"), cx);
            assert_eq!(unchanged.updated, 0);
            assert!(
                !reconciler
                    .node(root)
                    .expect("root")
                    .element
                    .state
                    .layout
                    .dirty,
                "an identical rebuild leaves the laid-out tree clean"
            );
            assert!(
                !reconciler
                    .node(children[1])
                    .expect("label")
                    .element
                    .state
                    .layout
                    .dirty
            );
        });
    }

    /// The declaration reaches the runtime: the box paints the fill and radius it stated,
    /// and its declared offset displaces the drawn rect.
    #[test]
    fn a_declared_background_and_offset_reach_the_runtime() {
        with_cx(|cx| {
            let fill = Color::from_rgba8(30, 60, 90, 255);
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                div().padding(Insets::all(10.0)).child(
                    div()
                        .size(SizeClass::fixed(80.0, 20.0))
                        .background_color(fill)
                        .border_radius(4.0)
                        .offset(10.0, 6.0),
                ),
                cx,
            );
            let root = solve(&mut reconciler);
            let card = reconciler.node(root).expect("root").children[0];
            let node = reconciler.node(card).expect("card");
            assert_eq!(node.element.state.paint.current.fill, fill);
            assert_eq!(node.element.state.paint.current.radius.tl, 4.0);
            assert_eq!(
                node.element.state.paint.current, node.element.state.paint.target,
                "a mount lands at its declaration instead of travelling"
            );
            let laid_out = node.element.state.layout.border_box.origin;
            assert_eq!(
                node.element.state.visual_rect().origin,
                Point::new(laid_out.x + 10.0, laid_out.y + 6.0),
                "the declared offset displaces the drawn rect"
            );

            let viewport = Rect::new(0.0, 0.0, 400.0, 300.0);
            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_into(&mut list, &reconciler, viewport);
            let painted = list
                .prims
                .rects
                .iter()
                .find(|rect| rect.fill == fill)
                .expect("the declared fill is painted");
            assert_eq!(painted.radius.tl, 4.0);
            assert_eq!(painted.rect.origin, node.element.state.visual_rect().origin);

            // A changed declaration moves the same node; without a clock the values land.
            let other = Color::from_rgba8(90, 60, 30, 255);
            reconciler.render_with_stats(
                div().padding(Insets::all(10.0)).child(
                    div()
                        .size(SizeClass::fixed(80.0, 20.0))
                        .background_color(other)
                        .border_radius(2.0)
                        .offset(4.0, 0.0),
                ),
                cx,
            );
            solve(&mut reconciler);
            let node = reconciler.node(card).expect("card");
            assert_eq!(node.element.state.paint.current.fill, other);
            assert_eq!(node.element.state.paint.current.radius.tl, 2.0);
            assert_eq!(node.element.state.offsets.local, Point::new(4.0, 0.0));
        });
    }

    /// A declared curve keeps a changed value travelling: the fill blends, the translate
    /// the node owes is folded into where it draws, and both settle.
    #[test]
    fn a_declared_transition_travels_before_landing() {
        let red = Color::from_rgba8(200, 0, 0, 255);
        let blue = Color::from_rgba8(0, 0, 200, 255);
        let curve = AnimSpec::new(0.2, Easing::Linear);
        let mut anims = AnimStore::new();
        let mut reconciler = Reconciler::new();
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 300, 0.0, 0.0, 1.0, None);
            reconciler.render_with_stats(
                div().padding(Insets::all(10.0)).child(
                    div()
                        .size(SizeClass::fixed(40.0, 20.0))
                        .background_color(red),
                ),
                &mut cx,
            );
        }
        let root = solve(&mut reconciler);
        let card = reconciler.node(root).expect("root").children[0];
        let start = reconciler
            .node(card)
            .expect("card")
            .element
            .state
            .visual_rect()
            .origin;

        {
            let mut cx = Cx::new(&mut anims, 0, 400, 300, 0.0, 0.0, 1.0, None);
            reconciler.render_with_stats(
                div().padding(Insets::all(10.0)).child(
                    div()
                        .size(SizeClass::fixed(40.0, 20.0))
                        .background_color(blue)
                        .animate_offset(Point::new(20.0, 0.0), curve)
                        .transition(PaintProperty::Fill, curve),
                ),
                &mut cx,
            );
        }
        solve(&mut reconciler);
        let node = reconciler.node(card).expect("card");
        assert_eq!(
            node.element.state.paint.current.fill, red,
            "a transition states the target and leaves the onscreen value alone"
        );
        assert_eq!(node.element.state.paint.target.fill, blue);
        assert_eq!(node.element.state.offsets.local, Point::new(20.0, 0.0));

        {
            let mut cx = Cx::new(&mut anims, 0, 400, 300, 0.0, 0.0, 1.0, None);
            assert!(
                reconciler.advance_paint(&mut cx),
                "the leg has just started, so a later frame still changes the picture"
            );
        }
        let node = reconciler.node(card).expect("card");
        assert_eq!(
            node.element.state.visual_rect().origin,
            start,
            "at t=0 the node draws where it was, not at its new declaration"
        );

        {
            let mut cx = Cx::new(&mut anims, 0, 400, 300, 0.1, 0.1, 1.0, None);
            reconciler.advance_paint(&mut cx);
        }
        let node = reconciler.node(card).expect("card");
        let halfway = node.element.state.paint.current.fill;
        assert!(
            halfway != red && halfway != blue,
            "the fill blends through the leg, got {halfway:?}"
        );
        assert_eq!(
            node.element.state.visual_rect().origin,
            Point::new(start.x + 10.0, start.y)
        );

        {
            let mut cx = Cx::new(&mut anims, 0, 400, 300, 0.3, 0.3, 1.0, None);
            assert!(
                !reconciler.advance_paint(&mut cx),
                "a settled node asks for no further frame"
            );
        }
        let node = reconciler.node(card).expect("card");
        assert_eq!(node.element.state.paint.current.fill, blue);
        assert!(!node.element.state.paint.active());
        assert_eq!(
            node.element.state.visual_rect().origin,
            Point::new(start.x + 20.0, start.y)
        );
    }

    /// A container that cuts its content keeps a child pushed past its box off the list,
    /// while a child inside it still paints.
    #[test]
    fn a_clipped_child_paints_nothing_outside_its_container() {
        let inside = Color::from_rgba8(10, 20, 30, 255);
        let outside = Color::from_rgba8(200, 10, 10, 255);
        let clip = crate::layout::Clip {
            x: crate::layout::Overflow::Hidden,
            y: crate::layout::Overflow::Hidden,
        };
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                div()
                    .size(SizeClass::fixed(100.0, 100.0))
                    .clip(clip)
                    .child(
                        div()
                            .size(SizeClass::fixed(40.0, 20.0))
                            .background_color(inside),
                    )
                    .child(
                        div()
                            .size(SizeClass::fixed(40.0, 20.0))
                            .offset(120.0, 0.0)
                            .background_color(outside),
                    ),
                cx,
            );
            solve(&mut reconciler);
            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_into(
                &mut list,
                &reconciler,
                Rect::new(0.0, 0.0, 400.0, 300.0),
            );
            assert!(
                list.prims.rects.iter().any(|rect| rect.fill == inside),
                "a child inside the clip still paints"
            );
            assert!(
                !list.prims.rects.iter().any(|rect| rect.fill == outside),
                "a child past the clip must not paint"
            );
        });
    }

    /// Painting into the session's list again must drop the previous frame's primitives.
    #[test]
    fn a_reused_draw_list_forgets_the_previous_frame() {
        let red = Color::from_rgba8(200, 0, 0, 255);
        let blue = Color::from_rgba8(0, 0, 200, 255);
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                div()
                    .size(SizeClass::fixed(80.0, 20.0))
                    .background_color(red),
                cx,
            );
            solve(&mut reconciler);
            let viewport = Rect::new(0.0, 0.0, 400.0, 300.0);
            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_into(&mut list, &reconciler, viewport);
            assert!(list.prims.rects.iter().any(|rect| rect.fill == red));

            reconciler.render_with_stats(
                div()
                    .size(SizeClass::fixed(80.0, 20.0))
                    .background_color(blue),
                cx,
            );
            solve(&mut reconciler);
            crate::render::draw::paint_reconciler_into(&mut list, &reconciler, viewport);
            assert!(
                !list.prims.rects.iter().any(|rect| rect.fill == red),
                "a reused list must not keep the previous frame's primitives"
            );
            assert!(list.prims.rects.iter().any(|rect| rect.fill == blue));
        });
    }

    /// A declared picture paints when the host holds it, and an unregistered one paints
    /// nothing: a quad with no texture would only show garbage.
    #[test]
    fn a_declared_picture_paints_only_while_the_host_holds_it() {
        use crate::foundation::colour::ContentColour;
        use crate::render::draw::{ImageEntry, ImageSource, Sampling};
        use crate::tree::ImageFit;
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                div()
                    .size(SizeClass::fixed(200.0, 100.0))
                    .background_image(7, ImageFit::Fill),
                cx,
            );
            solve(&mut reconciler);
            let viewport = Rect::new(0.0, 0.0, 400.0, 300.0);
            let mut images = crate::render::images::ImageTable::default();
            images.register(ImageEntry {
                id: 7,
                width: 40,
                height: 20,
                source: ImageSource::Pixels(Arc::new(vec![0; 40 * 20 * 4])),
                colour: ContentColour::SDR,
                sampling: Sampling::Smooth,
            });
            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_with_images(
                &mut list,
                &reconciler,
                viewport,
                &mut images,
            );
            assert_eq!(list.images.len(), 1, "the picture is uploaded once");
            let prim = list
                .prims
                .images
                .first()
                .expect("a registered picture paints");
            assert_eq!(prim.texture, 0);
            assert_eq!(prim.rect, Rect::new(0.0, 0.0, 200.0, 100.0));
            assert_eq!(prim.src, Rect::new(0.0, 0.0, 40.0, 20.0));

            reconciler.render_with_stats(
                div()
                    .size(SizeClass::fixed(200.0, 100.0))
                    .background_image(9, ImageFit::Fill),
                cx,
            );
            solve(&mut reconciler);
            crate::render::draw::paint_reconciler_with_images(
                &mut list,
                &reconciler,
                viewport,
                &mut images,
            );
            assert!(
                list.prims.images.is_empty(),
                "a picture the host does not hold paints nothing"
            );
        });
    }

    /// A fixed-size child the engine may keep while its width and reads hold.
    struct Steady {
        width: f32,
    }

    crate::view::test_declaration!(Steady, |_| None, Steady::props_fingerprint);
    impl Steady {
        fn props_fingerprint(&self) -> Option<u64> {
            Some(crate::tree::template::props_hash(&self.width.to_bits()))
        }

        fn declare(
            self,
            cx: &mut Cx<'_>,
            tree: &mut crate::tree::template::ElementTree,
        ) -> crate::tree::template::ElementId {
            div()
                .size(SizeClass::fixed(self.width, 20.0))
                .background_color(Color::from_rgba8(10, 20, 30, 255))
                .declare(cx, tree)
        }
    }

    /// A child whose label moves with the count, so the row around it re-measures.
    struct Ticker {
        count: crate::reactive::signal::Signal<i32>,
    }

    crate::view::test_declaration!(Ticker, |_| None, Ticker::props_fingerprint);
    impl Ticker {
        fn props_fingerprint(&self) -> Option<u64> {
            Some(0)
        }

        fn declare(
            self,
            cx: &mut Cx<'_>,
            tree: &mut crate::tree::template::ElementTree,
        ) -> crate::tree::template::ElementId {
            let value = self.count.get();
            text(format!("{value}"))
                .color(Color::BLACK)
                .declare(cx, tree)
        }
    }

    fn page(count: &crate::reactive::signal::Signal<i32>, width: f32) -> Div {
        div()
            .row()
            .padding(Insets::all(8.0))
            .gap(4.0)
            .child(Ticker {
                count: count.clone(),
            })
            .child(Steady { width })
    }

    /// What a frame painted, keyed by declaration route.
    fn frame_prints(
        reconciler: &Reconciler,
    ) -> (
        crate::foundation::collections::FastMap<Id, (Rect, u64)>,
        Vec<(Rect, Vec<crate::render::effect::Effect>)>,
    ) {
        let mut list = crate::render::draw::DrawList::default();
        crate::render::draw::paint_reconciler_into(
            &mut list,
            reconciler,
            Rect::new(0.0, 0.0, 400.0, 300.0),
        );
        (
            crate::render::damage::fingerprints(
                &list,
                |nid| reconciler.node(nid).map(|node| node.route),
                |_| 0,
            ),
            crate::render::damage::layer_prints(&list),
        )
    }

    /// A frame updated in place must paint exactly what a from-scratch build of the same
    /// declaration does — through a reused child and through one whose props moved.
    #[test]
    fn an_incremental_frame_paints_what_a_from_scratch_build_does() {
        let store = crate::reactive::signal::SignalStore::shared();
        let count = crate::reactive::signal::Signal::new(&store, Id::str("count"), || 0i32);
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            let mut live = Reconciler::new();
            for (frame, width, bump) in [
                (0u32, 40.0f32, false),
                (1, 40.0, false),
                (2, 40.0, true),
                (3, 60.0, true),
            ] {
                if bump {
                    count.update(|value| *value += 10000);
                }
                let stats = live.render_with_stats(page(&count, width), cx);
                if frame == 1 || frame == 2 {
                    assert!(
                        stats.skipped > 0,
                        "frame {frame}: nothing was reused, so the oracle saw nothing"
                    );
                }
                solve(&mut live);

                let mut fresh = Reconciler::new();
                fresh.render_with_stats(page(&count, width), cx);
                solve(&mut fresh);
                assert_eq!(
                    frame_prints(&live),
                    frame_prints(&fresh),
                    "frame {frame}: an incremental frame must paint what a fresh one does"
                );
            }
        });
    }

    /// Declared opacity paints through a group layer, and a declared scale transforms the
    /// painted pixels without touching layout.
    #[test]
    fn a_declared_opacity_and_scale_reach_the_draw_list() {
        let fill = Color::from_rgba8(10, 20, 30, 255);
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                div()
                    .size(SizeClass::fixed(100.0, 50.0))
                    .background_color(fill)
                    .opacity(0.5)
                    .scale(2.0),
                cx,
            );
            solve(&mut reconciler);
            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_into(
                &mut list,
                &reconciler,
                Rect::new(0.0, 0.0, 400.0, 300.0),
            );
            let layer = list
                .layers
                .first()
                .expect("group opacity needs a layer of its own");
            assert_eq!(layer.opacity(), Some(0.5), "the layer carries the opacity");
            assert_eq!(layer.bounds, Rect::new(0.0, 0.0, 200.0, 100.0));
            let painted = list
                .prims
                .rects
                .iter()
                .find(|rect| rect.fill == fill)
                .expect("the box still paints");
            assert_eq!(
                painted.rect,
                Rect::new(0.0, 0.0, 200.0, 100.0),
                "the declared scale transforms the drawn box"
            );
            assert_eq!(
                list.shape_scale, 1.0,
                "the subtree's scale must not leak to the rest of the frame"
            );
        });
    }

    /// An effect layer keeps a target when its kernel covers enough of the frame, and a
    /// small one recomputes instead; an offscreen container always keeps one.
    #[test]
    fn only_a_kernel_layer_worth_its_copy_keeps_a_cached_target() {
        fn layers(
            cx: &mut Cx<'_>,
            width: f32,
            height: f32,
        ) -> (NodeId, crate::render::draw::DrawList) {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                div()
                    .size(SizeClass::fixed(width, height))
                    .effects(vec![crate::Effect::blur(4, 2.0)]),
                cx,
            );
            let root = solve(&mut reconciler);
            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_into(
                &mut list,
                &reconciler,
                Rect::new(0.0, 0.0, 400.0, 300.0),
            );
            (root, list)
        }

        with_cx(|cx| {
            let (root, big) = layers(cx, 300.0, 200.0);
            let layer = big.layers.first().expect("an effect needs a layer");
            assert_eq!(
                layer.effects.len(),
                1,
                "the layer carries the declared kernel"
            );
            assert_eq!(
                layer.cache_key,
                Some(((root.generation() as u64) << 32) | root.index() as u64)
            );

            let (_, small) = layers(cx, 50.0, 50.0);
            assert_eq!(
                small.layers.first().expect("still layered").cache_key,
                None,
                "a small kernel recomputes instead of paying for the copy"
            );

            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(div().size(SizeClass::fixed(50.0, 50.0)).offscreen(), cx);
            let root = solve(&mut reconciler);
            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_into(
                &mut list,
                &reconciler,
                Rect::new(0.0, 0.0, 400.0, 300.0),
            );
            assert_eq!(
                list.layers.first().expect("offscreen layers").cache_key,
                Some(((root.generation() as u64) << 32) | root.index() as u64),
                "an offscreen subtree keeps its target whatever its size"
            );
        });
    }

    /// A declared backdrop paints before the node's box and is diffed under its owner, so
    /// moving a frost damages both where it was and where it is.
    #[test]
    fn a_declared_backdrop_is_diffed_under_its_node() {
        use crate::render::damage::{FramePrints, backdrop_prints, diff_frame};
        use crate::tree::BackdropBlur;

        fn key(reconciler: &Reconciler, nid: NodeId) -> Option<Id> {
            reconciler.node(nid).map(|node| node.route)
        }

        fn prints(
            reconciler: &Reconciler,
            list: &crate::render::draw::DrawList,
        ) -> FramePrints<Id> {
            FramePrints {
                nodes: crate::render::damage::fingerprints(list, |nid| key(reconciler, nid), |_| 0),
                layers: crate::render::damage::layer_prints(list),
                backdrops: backdrop_prints(list, |nid| key(reconciler, nid)),
            }
        }

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                div().size(SizeClass::fixed(200.0, 100.0)).child(
                    div()
                        .size(SizeClass::fixed(50.0, 50.0))
                        .backdrop_blur(BackdropBlur::css(4.0)),
                ),
                cx,
            );
            let root = solve(&mut reconciler);
            let frost = reconciler.node(root).expect("root").children[0];
            let viewport = Rect::new(0.0, 0.0, 400.0, 300.0);

            let mut list = crate::render::draw::DrawList::default();
            crate::render::draw::paint_reconciler_into(&mut list, &reconciler, viewport);
            let entry = *list.backdrops.first().expect("the frost paints");
            assert_eq!(entry.owner, frost, "the frost is owned by its node");
            let before = Rect::new(0.0, 0.0, 50.0, 50.0);
            assert_eq!(entry.rect, before);

            let mut previous = FramePrints::<Id>::default();
            let current = prints(&reconciler, &list);
            let mut damage = crate::render::damage::DamageAccum::new();
            diff_frame(&current, &mut previous, &mut damage);
            assert_eq!(
                damage.finish(),
                crate::render::damage::Damage::Rects(vec![before]),
                "a new frost claims its own area"
            );

            reconciler.render_with_stats(
                div().size(SizeClass::fixed(200.0, 100.0)).child(
                    div()
                        .size(SizeClass::fixed(50.0, 50.0))
                        .offset(60.0, 0.0)
                        .backdrop_blur(BackdropBlur::css(4.0)),
                ),
                cx,
            );
            solve(&mut reconciler);
            crate::render::draw::paint_reconciler_into(&mut list, &reconciler, viewport);
            let moved = Rect::new(60.0, 0.0, 50.0, 50.0);
            assert_eq!(list.backdrops[0].rect, moved);
            let current = prints(&reconciler, &list);
            let mut damage = crate::render::damage::DamageAccum::new();
            diff_frame(&current, &mut previous, &mut damage);
            let crate::render::damage::Damage::Rects(rects) = damage.finish() else {
                panic!("a moved frost damages rects");
            };
            assert!(rects.contains(&before), "the vacated area repaints");
            assert!(rects.contains(&moved), "the new area repaints");
        });
    }

    /// A changed declaration dirties its node and every ancestor, so the cache
    /// cannot serve a measurement from before the change.
    #[test]
    fn a_changed_template_dirties_its_ancestors_for_the_next_solve() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(sample("hello"), cx);
            let root = solve(&mut reconciler);
            let label = reconciler.node(root).expect("root").children[1];
            let before = reconciler.node(label).expect("label");
            let height = before.element.state.layout.border_box.size.h;

            reconciler.render_with_stats(
                sample("a sentence long enough to wrap inside the offered width"),
                cx,
            );
            assert!(
                reconciler
                    .node(label)
                    .expect("label")
                    .element
                    .state
                    .layout
                    .dirty
            );
            assert!(
                reconciler
                    .node(root)
                    .expect("root")
                    .element
                    .state
                    .layout
                    .dirty
            );

            solve(&mut reconciler);
            let after = reconciler.node(label).expect("label");
            assert!(after.element.state.layout.border_box.size.h > height);
            assert!(
                after.element.state.layout.border_box.size.w <= 390.0,
                "the wrapped text stays inside the root's padding box"
            );
            assert!(
                !reconciler
                    .node(root)
                    .expect("root")
                    .element
                    .state
                    .layout
                    .dirty,
                "the next solve cleans the tree again"
            );
        });
    }
}
