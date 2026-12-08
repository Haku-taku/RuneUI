use std::cell::Cell;

use taffy::geometry::Size;
use taffy::prelude::{AvailableSpace, Display, Style};
use taffy::tree::{DetailedLayoutInfo, Layout, LayoutInput, LayoutOutput, RunMode};
use taffy::{
    BlockContext, Cache, CacheTree, DetailedGridInfo, LayoutBlockContainer, LayoutContainingBlock,
    LayoutFlexboxContainer, LayoutGridContainer, LayoutPartialTree, NodeId, TraversePartialTree,
    compute_block_layout, compute_cached_layout, compute_flexbox_layout, compute_grid_layout,
    compute_hidden_layout, compute_oof_layout, compute_root_layout,
};

struct Node<Context> {
    style: Style,
    context: Context,
    children: Vec<NodeId>,
    geometry_parent: Option<NodeId>,
    parent: Option<NodeId>,
    layout: Layout,
    cache: Cache,
    hoisted: Vec<NodeId>,
    details: DetailedLayoutInfo,
    last_measure_input: Option<LayoutInput>,
}

pub(super) struct LayoutTree<Context> {
    nodes: Vec<Node<Context>>,
    invalid: Cell<bool>,
    empty_style: Style,
    pub(super) calculations: Calculations,
}

impl<Context> LayoutTree<Context> {
    pub(super) fn new() -> Self {
        Self {
            nodes: Vec::new(),
            invalid: Cell::new(false),
            empty_style: Style::DEFAULT,
            calculations: Calculations::default(),
        }
    }

    pub(super) fn new_leaf(&mut self, style: Style, context: Context) -> NodeId {
        let id = NodeId::from(self.nodes.len());
        self.nodes.push(Node {
            style,
            context,
            children: Vec::new(),
            geometry_parent: None,
            parent: None,
            layout: Layout::with_order(0),
            cache: Cache::new(),
            hoisted: Vec::new(),
            details: DetailedLayoutInfo::None,
            last_measure_input: None,
        });
        id
    }

    pub(super) fn update(&mut self, id: NodeId, style: Style) -> bool {
        let Some(node) = self.node_mut(id) else {
            return false;
        };
        let changed = node.style != style;
        node.style = style;
        changed
    }

    pub(super) fn children_match(&self, id: NodeId, children: &[NodeId]) -> bool {
        self.node(id).is_some_and(|node| node.children == children)
    }

    pub(super) fn invalidate(&mut self, id: NodeId) {
        if let Some(node) = self.node_mut(id) {
            node.cache.clear();
            node.last_measure_input = None;
        }
    }

    pub(super) fn recycle(&mut self, id: NodeId, style: Style, context: Context) {
        if let Some(node) = self.node_mut(id) {
            *node = Node {
                style,
                context,
                children: Vec::new(),
                geometry_parent: None,
                parent: None,
                layout: Layout::with_order(0),
                cache: Cache::new(),
                hoisted: Vec::new(),
                details: DetailedLayoutInfo::None,
                last_measure_input: None,
            };
        }
    }

    pub(super) fn retire(&mut self, id: NodeId) {
        if let Some(node) = self.node_mut(id) {
            node.cache.clear();
            node.children.clear();
            node.hoisted.clear();
            node.geometry_parent = None;
            node.parent = None;
            node.details = DetailedLayoutInfo::None;
        }
    }

    fn invalidate_subtree(&mut self, id: NodeId) {
        self.invalidate(id);
        let children = self
            .node(id)
            .map(|node| node.children.clone())
            .unwrap_or_default();
        for child in children {
            self.invalidate_subtree(child);
        }
    }

    pub(super) fn set_children(&mut self, id: NodeId, children: Vec<NodeId>) {
        let children_changed = !self.children_match(id, &children);
        for child in &children {
            if self
                .node(*child)
                .is_some_and(|node| node.parent != Some(id) || node.geometry_parent.is_none())
            {
                self.invalidate_subtree(*child);
                if let Some(node) = self.node_mut(*child) {
                    node.geometry_parent = Some(id);
                    node.parent = Some(id);
                }
            }
        }
        if children_changed && let Some(node) = self.node_mut(id) {
            node.children = children;
        }
    }

    fn node(&self, id: NodeId) -> Option<&Node<Context>> {
        let node = self.nodes.get(usize::from(id));
        if node.is_none() {
            self.invalid.set(true);
        }
        node
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node<Context>> {
        let node = self.nodes.get_mut(usize::from(id));
        if node.is_none() {
            self.invalid.set(true);
        }
        node
    }

    pub(super) fn layout(&self, id: NodeId) -> Option<&Layout> {
        self.nodes.get(usize::from(id)).map(|node| &node.layout)
    }

    #[cfg(test)]
    pub(super) fn set_test_location(&mut self, id: NodeId, location: taffy::geometry::Point<f32>) {
        if let Some(node) = self.node_mut(id) {
            node.layout.location = location;
        }
    }

    pub(super) fn relative_location(
        &self,
        child: NodeId,
        parent: NodeId,
    ) -> Option<taffy::geometry::Point<f32>> {
        let node = self.node(child)?;
        if node.geometry_parent == Some(parent) {
            return Some(node.layout.location);
        }
        let origin = |mut id| {
            let mut point = taffy::geometry::Point::ZERO;
            for _ in 0..=self.nodes.len() {
                let node = self.node(id)?;
                point.x += node.layout.location.x;
                point.y += node.layout.location.y;
                match node.geometry_parent {
                    Some(parent) => id = parent,
                    None => return Some(point),
                }
            }
            self.invalid.set(true);
            None
        };
        let child = origin(child)?;
        let parent = origin(parent)?;
        Some(taffy::geometry::Point {
            x: child.x - parent.x,
            y: child.y - parent.y,
        })
    }

    pub(super) fn compute_layout(
        &mut self,
        root: NodeId,
        available: Size<AvailableSpace>,
        measure: impl FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
    ) -> Option<()> {
        let mut view = LayoutView {
            tree: self,
            measure,
        };
        compute_root_layout(&mut view, root, available);
        (!view.tree.invalid.get() && !view.tree.calculations.invalid.get()).then_some(())
    }

    pub(super) fn compute_detached(
        &mut self,
        root: NodeId,
        available: Size<AvailableSpace>,
        forced: Size<Option<f32>>,
        viewport: crate::foundation::geom::Rect,
        origin: crate::foundation::geom::Point,
        measure: impl FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
    ) -> Option<()> {
        use taffy::geometry::{Line, Point};
        use taffy::tree::{OofPositioningArea, RequestedAxis, SizingMode};
        use taffy::{ContainingBlockClaims, Direction};
        use taffy::{ResolveOrZero, compute_oof_layout_for_area};

        let style = &mut self.node_mut(root)?.style;
        let declared_style = style.clone();
        if forced.width.is_some() {
            style.size.width = taffy::prelude::auto();
            style.min_size.width = taffy::prelude::auto();
            style.max_size.width = taffy::prelude::auto();
        }
        if forced.height.is_some() {
            style.size.height = taffy::prelude::auto();
            style.min_size.height = taffy::prelude::auto();
            style.max_size.height = taffy::prelude::auto();
        }
        let mut view = LayoutView {
            tree: self,
            measure,
        };
        let mut output = view.compute(
            root,
            LayoutInput {
                run_mode: RunMode::PerformLayout,
                sizing_mode: SizingMode::InherentSize,
                axis: RequestedAxis::Both,
                known_dimensions: forced,
                known_dimensions_are_definite: Size {
                    width: true,
                    height: true,
                },
                parent_size: Size {
                    width: Some(viewport.size.w),
                    height: Some(viewport.size.h),
                },
                available_space: available,
                vertical_margins_are_collapsible: Line::FALSE,
            },
            None,
        );
        let style = view.tree.node(root)?.style.clone();
        let resolve = |handle, basis| view.tree.calculations.resolve(handle, basis);
        let padding = style
            .padding
            .resolve_or_zero(Some(viewport.size.w), resolve);
        let border = style.border.resolve_or_zero(Some(viewport.size.w), resolve);
        view.set_unrounded_layout(
            root,
            &Layout {
                size: output.size,
                padding,
                border,
                scrollable_overflow_rect: output.scrollable_overflow_rect,
                ..Layout::with_order(0)
            },
        );
        let positioned = compute_oof_layout_for_area(
            &mut view,
            root,
            output.oof_candidates.take().as_slice(),
            OofPositioningArea {
                size: Size {
                    width: viewport.size.w,
                    height: viewport.size.h,
                },
                offset: Point {
                    x: viewport.origin.x - origin.x,
                    y: viewport.origin.y - origin.y,
                },
            },
            Direction::Ltr,
            ContainingBlockClaims::ALL,
        );
        view.add_hoisted_children(root, &positioned.hoisted);
        if let Some(node) = view.tree.node_mut(root) {
            node.style = declared_style;
        }
        (!view.tree.invalid.get() && !view.tree.calculations.invalid.get()).then_some(())
    }
}

#[derive(Default)]
pub(super) struct Calculations {
    values: Vec<crate::layout::Calculation>,
    invalid: Cell<bool>,
}

impl Calculations {
    pub(super) fn len(&self) -> usize {
        self.values.len()
    }

    pub(super) fn register(
        &mut self,
        value: crate::layout::Calculation,
    ) -> taffy::style::CalcHandle {
        if let Some(index) = self.values.iter().position(|known| *known == value) {
            return taffy::style::CalcHandle::from_bits(((index + 1) as u64) << 3);
        }
        self.values.push(value);
        taffy::style::CalcHandle::from_bits((self.values.len() as u64) << 3)
    }

    pub(super) fn resolve(&self, handle: taffy::style::CalcHandle, basis: f32) -> f32 {
        let value = (handle.to_bits() >> 3)
            .checked_sub(1)
            .and_then(|index| self.values.get(index as usize))
            .and_then(|value| value.resolve(Some(basis)));
        match value {
            Some(value) => value,
            None => {
                self.invalid.set(true);
                f32::NAN
            }
        }
    }
}

struct LayoutView<'a, Context, Measure> {
    tree: &'a mut LayoutTree<Context>,
    measure: Measure,
}

impl<Context, Measure> LayoutView<'_, Context, Measure>
where
    Measure: FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
{
    fn compute(
        &mut self,
        id: NodeId,
        inputs: LayoutInput,
        block: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            return compute_hidden_layout(self, id);
        }
        compute_cached_layout(self, id, inputs, |tree, id, inputs| {
            let Some(node) = tree.tree.node(id) else {
                return LayoutOutput::HIDDEN;
            };
            let mut output = match (node.style.display, node.children.is_empty()) {
                (Display::None, _) => compute_hidden_layout(tree, id),
                (Display::Block, false) => compute_block_layout(tree, id, inputs, block),
                (Display::FlowRoot, false) => compute_block_layout(tree, id, inputs, None),
                (Display::Flex, false) => compute_flexbox_layout(tree, id, inputs),
                (Display::Grid, false) => compute_grid_layout(tree, id, inputs),
                (_, true) => {
                    let output =
                        (tree.measure)(inputs, &node.context, &node.style, &tree.tree.calculations);
                    if let Some(node) = tree.tree.node_mut(id) {
                        node.last_measure_input = Some(inputs);
                    }
                    let mut parent = tree.tree.node(id).and_then(|node| node.parent);
                    while let Some(id) = parent {
                        if let Some(node) = tree.tree.node_mut(id) {
                            node.cache.clear();
                            parent = node.parent;
                        } else {
                            break;
                        }
                    }
                    output
                }
            };
            if inputs.run_mode == RunMode::PerformLayout {
                compute_oof_layout(tree, id, &mut output);
            }
            output
        })
    }
}

impl<Context, Measure> TraversePartialTree for LayoutView<'_, Context, Measure> {
    type ChildIter<'a>
        = std::iter::Copied<std::slice::Iter<'a, NodeId>>
    where
        Self: 'a;

    fn child_ids(&self, id: NodeId) -> Self::ChildIter<'_> {
        self.tree
            .node(id)
            .map_or(&[][..], |node| node.children.as_slice())
            .iter()
            .copied()
    }

    fn child_count(&self, id: NodeId) -> usize {
        self.tree.node(id).map_or(0, |node| node.children.len())
    }

    fn get_child_id(&self, id: NodeId, index: usize) -> NodeId {
        match self.tree.node(id).and_then(|node| node.children.get(index)) {
            Some(child) => *child,
            None => {
                self.tree.invalid.set(true);
                NodeId::from(usize::MAX)
            }
        }
    }
}

impl<Context, Measure> LayoutPartialTree for LayoutView<'_, Context, Measure>
where
    Measure: FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
{
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type CustomIdent = String;

    fn get_core_container_style(&self, id: NodeId) -> Self::CoreContainerStyle<'_> {
        self.tree
            .node(id)
            .map_or(&self.tree.empty_style, |node| &node.style)
    }

    fn set_unrounded_layout(&mut self, id: NodeId, layout: &Layout) {
        if let Some(node) = self.tree.node_mut(id) {
            node.layout = *layout;
        }
    }

    fn resolve_calc_value(&self, handle: taffy::style::CalcHandle, basis: f32) -> f32 {
        self.tree.calculations.resolve(handle, basis)
    }

    fn compute_child_layout(&mut self, id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.compute(id, inputs, None)
    }
}

impl<Context, Measure> LayoutContainingBlock for LayoutView<'_, Context, Measure>
where
    Measure: FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
{
    type OofItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_oof_item_style(&self, id: NodeId) -> Self::OofItemStyle<'_> {
        self.get_core_container_style(id)
    }

    fn clear_hoisted_children(&mut self, id: NodeId) {
        if let Some(node) = self.tree.node_mut(id) {
            node.hoisted.clear();
        }
    }

    fn add_hoisted_children(&mut self, id: NodeId, children: &[NodeId]) {
        for child in children {
            if let Some(node) = self.tree.node_mut(*child) {
                node.geometry_parent = Some(id);
            }
        }
        if let Some(node) = self.tree.node_mut(id) {
            node.hoisted.extend_from_slice(children);
        }
    }

    fn get_detailed_layout_info(&self, id: NodeId) -> &DetailedLayoutInfo {
        self.tree
            .node(id)
            .map_or(&DetailedLayoutInfo::None, |node| &node.details)
    }
}

impl<Context, Measure> CacheTree for LayoutView<'_, Context, Measure> {
    fn cache_get(&self, id: NodeId, inputs: &LayoutInput) -> Option<LayoutOutput> {
        self.tree.node(id).and_then(|node| {
            // Measurement also updates retained content, which must match this offer.
            if inputs.run_mode == RunMode::PerformLayout
                && node.children.is_empty()
                && node.last_measure_input != Some(*inputs)
            {
                return None;
            }
            node.cache.get(inputs)
        })
    }

    fn cache_store(&mut self, id: NodeId, inputs: &LayoutInput, output: LayoutOutput) {
        if let Some(node) = self.tree.node_mut(id) {
            node.cache.store(inputs, output);
        }
    }

    fn cache_clear(&mut self, id: NodeId) {
        if let Some(node) = self.tree.node_mut(id) {
            node.cache.clear();
        }
    }
}

impl<Context, Measure> LayoutBlockContainer for LayoutView<'_, Context, Measure>
where
    Measure: FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
{
    type BlockContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_block_container_style(&self, id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.get_core_container_style(id)
    }

    fn get_block_child_style(&self, id: NodeId) -> Self::BlockItemStyle<'_> {
        self.get_core_container_style(id)
    }

    fn compute_block_child_layout(
        &mut self,
        id: NodeId,
        inputs: LayoutInput,
        block: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        self.compute(id, inputs, block)
    }
}

impl<Context, Measure> LayoutFlexboxContainer for LayoutView<'_, Context, Measure>
where
    Measure: FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
{
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, id: NodeId) -> Self::FlexboxContainerStyle<'_> {
        self.get_core_container_style(id)
    }

    fn get_flexbox_child_style(&self, id: NodeId) -> Self::FlexboxItemStyle<'_> {
        self.get_core_container_style(id)
    }
}

impl<Context, Measure> LayoutGridContainer for LayoutView<'_, Context, Measure>
where
    Measure: FnMut(LayoutInput, &Context, &Style, &Calculations) -> LayoutOutput,
{
    type GridContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, id: NodeId) -> Self::GridContainerStyle<'_> {
        self.get_core_container_style(id)
    }

    fn get_grid_child_style(&self, id: NodeId) -> Self::GridItemStyle<'_> {
        self.get_core_container_style(id)
    }

    fn set_detailed_grid_info(&mut self, id: NodeId, details: DetailedGridInfo) {
        if let Some(node) = self.tree.node_mut(id) {
            node.details = DetailedLayoutInfo::Grid(Box::new(details));
        }
    }
}
