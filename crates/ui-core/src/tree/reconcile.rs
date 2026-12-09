//! The element reconciler: frame declarations in, retained elements out.
//!
//! Build scopes retain props, dependencies and lifecycle independently of their output.
//! Element identity preserves its declaring scope, own type and key; removed output
//! stays in the arena as `held` until the frame's retirement pass.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;

use smallvec::SmallVec;

use crate::content::update_content;
use crate::cx::{Cx, Reuse};
use crate::foundation::collections::FastMap;
use crate::foundation::geom::{Point, Rect};
use crate::foundation::id::{Id, NodeId};
use crate::layout::transition::{LayoutAnimState, LayoutProperty};
use crate::layout::{AxisSize, Len, LenInsets, Sizing};
use crate::render::images::ResourceSnapshot;
use crate::render::paint::{PaintProperty, PaintState};
use crate::style::BoxSide;
use crate::text::{LineHeight, TextMetrics, TextProperty, TextState};
use crate::tree::output::{
    FrameRegionId, FrameRegions, OutputItem, OutputRegions, Receiver, RegionId,
};
use crate::tree::template::{
    BuildScope, ElementArena, ElementId, ElementTree, Node, NodeInit, NodeInstance, ROOT_SCOPE,
    ScopeKind, TemplateId, node_path,
};
pub(crate) use crate::view::apply_decl as apply_view_decl;
use crate::view::build::BuildSession;

mod popup;

/// One collection's geometry as focus navigation sees it.
pub(crate) struct CollectionSnapshot {
    pub root: NodeId,
    pub generation: crate::CollectionGeneration,
    pub focus_mode: crate::CollectionFocusMode,
    pub viewport: crate::Size,
    /// Where content coordinate zero sits on the surface.
    pub origin: Point,
    declaration: crate::view::lazy::LazyDeclaration,
}

impl CollectionSnapshot {
    pub fn key(&self, index: usize) -> Option<Id> {
        self.declaration.key(index)
    }

    pub fn position(&self, identity: Id) -> Option<crate::CollectionPosition> {
        self.declaration.position(identity)
    }

    pub fn rect(&self, identity: Id) -> Option<Rect> {
        self.declaration.key_rectangle(identity, self.viewport)
    }

    pub fn visual_rect(&self, identity: Id) -> Option<Rect> {
        self.rect(identity)
            .map(|rectangle| rectangle.translate(self.origin))
    }
}

struct EnterStage {
    classes: crate::view::StageClasses,
    owner: std::rc::Rc<()>,
    phase: EnterPhase,
}

enum EnterPhase {
    Start(Option<f64>),
    Target,
    Running,
}

struct LeaveStage {
    classes: crate::view::StageClasses,
    owner: std::rc::Rc<()>,
    phase: LeavePhase,
    tree: crate::style::StyleTree,
    state: crate::view::StateSet,
    env: Option<std::sync::Arc<crate::env::Env>>,
    parent: Option<std::rc::Rc<dyn std::any::Any>>,
}

enum LeavePhase {
    Start(Option<f64>),
    Target,
    Running,
}

/// What one reconcile pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RenderStats {
    pub(crate) mounted: usize,
    pub(crate) updated: usize,
    pub(crate) reused: usize,
    pub(crate) retired: usize,
    /// Components whose retained subtree was kept without declaring again.
    pub(crate) skipped: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Identity {
    template: TemplateId,
    key: Option<Id>,
    owner: Id,
}

struct StagedOutput {
    scope: BuildScope,
    region: FrameRegionId,
    tree: ElementTree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FocusScopeId {
    pub region: RegionId,
    pub activation: Option<u64>,
}

pub(crate) struct FocusScopeInfo<'scope> {
    pub mount: FocusScopeId,
    pub parent: Option<FocusScopeId>,
    pub policy: &'scope crate::view::FocusScopePolicy,
    pub members: &'scope crate::foundation::collections::FastSet<NodeId>,
    pub initial_target: Option<NodeId>,
    pub fallback: Option<NodeId>,
    pub automatic_entry: bool,
    pub constraint_active: bool,
}

/// A keyed child keeps its route across reorder; an unkeyed one is placed by
/// position.
fn child_route(parent: Id, identity: Identity, position: u32) -> Id {
    node_path(
        parent.with(("owner", identity.owner)),
        identity.key,
        position,
        identity.template,
    )
}

fn root_route(identity: Identity) -> Id {
    Id::of(("ui-root", identity))
}

fn animation_id(node: &Node) -> Id {
    Id::of(("retained-animation", node.id))
}

impl Identity {
    fn of_node(node: &Node) -> Self {
        Self {
            template: node.template,
            key: node.key,
            owner: node.owner,
        }
    }

    fn of_tree(tree: &ElementTree, id: ElementId) -> Self {
        Self {
            template: tree.template_of(id),
            key: tree.key_of(id),
            owner: tree.owner_of(id),
        }
    }
}

/// The retained tree and the one walk that updates it.
pub struct Reconciler {
    signals: std::cell::RefCell<Option<crate::reactive::signal::TreeSubscription>>,
    task_mounts: Rc<crate::tasks::MountedTasks>,
    events: Rc<crate::view::EventRuntime>,
    clipboard_reads: std::cell::RefCell<Vec<crate::input::clipboard::ClipboardReadOperation>>,
    clipboard_writes: std::cell::RefCell<Vec<crate::input::clipboard::ClipboardContent>>,
    scroll_operations: std::cell::RefCell<Vec<crate::input::scroll::request::ScrollOperation>>,
    id_scrolls: std::cell::RefCell<Vec<crate::cx::ScrollRequest>>,
    focus_requests: std::cell::RefCell<Vec<crate::tree::reference::MountedTarget>>,
    runtime: Rc<()>,
    layout_revision: u64,
    layout_clean_revision: Cell<u64>,
    virtual_layout_clean_revision: Cell<u64>,
    #[cfg(test)]
    layout_pending_scans: Cell<usize>,
    #[cfg(test)]
    virtual_layout_pending_scans: Cell<usize>,
    virtual_pins: Vec<NodeId>,
    entering: FastMap<NodeId, EnterStage>,
    leaving: FastMap<NodeId, LeaveStage>,
    paint_children: FastMap<NodeId, SmallVec<[NodeId; 8]>>,
    outgoing_roots: SmallVec<[NodeId; 2]>,
    arena: ElementArena,
    nodes_by_id: FastMap<Id, NodeId>,
    scroll_candidates: Vec<NodeId>,
    editor_nodes: Vec<NodeId>,
    #[cfg(test)]
    node_id_fallbacks: Cell<usize>,
    scopes: FastMap<Id, BuildScope>,
    lazy_receivers: FastMap<Id, Option<Id>>,
    lazy_boundaries: FastMap<NodeId, Id>,
    regions: OutputRegions,
    region_placements: FastMap<RegionId, (NodeId, usize)>,
    region_placement_keys: FastMap<NodeId, SmallVec<[RegionId; 8]>>,
    focus_members: FastMap<RegionId, crate::foundation::collections::FastSet<NodeId>>,
    #[cfg(test)]
    region_placement_fallbacks: Cell<usize>,
    popups: FastMap<Id, popup::PopupActivation>,
    promoted: FastMap<NodeId, popup::PromotedRoot>,
    next_promotion: u64,
    panel_surfaces: bool,
    output_bounds: Option<Rect>,
    platform_panels: Vec<crate::layout::PlatformPanel>,
    panel_presentation: FastMap<NodeId, bool>,
    receivers: FastMap<NodeId, Receiver<NodeId, RegionId>>,
    projections: Vec<crate::tree::template::ProjectionRecord<NodeId>>,
    retired_scopes: Vec<BuildScope>,
    root: Option<NodeId>,
    /// The app's root function is not replayable through a retained component.
    root_reads: Vec<crate::reactive::memo::Dep>,
    resources: std::rc::Rc<ResourceSnapshot>,
    retired_resources: FastMap<NodeId, std::rc::Rc<ResourceSnapshot>>,
    held: Vec<NodeId>,
    /// Properties a snap cleared this pass; their stored legs go on the next advance.
    paint_resets: Vec<(Id, PaintProperty)>,
    /// Text metrics a snap cleared this pass; their legs go on the next advance.
    text_resets: Vec<(Id, TextProperty)>,
    /// Layout properties a snap cleared this pass; their legs go on the next advance.
    layout_resets: Vec<(Id, LayoutProperty)>,
    /// The last advance folded a translate, so one more fold is owed when it lands.
    paint_folded: bool,
    /// Reused between renders so a frame does not reallocate the declaration arena.
    tree: ElementTree,
    /// Scopes whose subtree must be rebuilt on the next pass, by declaration path.
    pending_build_scopes: crate::foundation::collections::FastSet<Id>,
    force_full_build: bool,
    /// Component values whose subtree was just inserted, mounted after the walk.
    mounted: Vec<(Id, NodeInstance)>,
    /// Nodes inserted this pass, whose paint state starts at the resolved declaration.
    style_mounts: Vec<NodeId>,
    /// The viewport and root style layer the last pass resolved under. A difference
    /// rematches every element; per-provider versions replace this fallback later.
    style_frame: Option<(
        crate::foundation::geom::Size,
        Option<std::sync::Arc<crate::env::Env>>,
    )>,
    style_tree: Option<crate::style::StyleTree>,
}

/// What [`Reconciler::rebuild_pending_scopes`] made of the queue.
///
/// The frame answers them differently: a rebuilt queue finishes the frame, an idle
/// one may still owe a style pass, and a full one cannot be served by either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildOutcome {
    /// The queued scopes re-declared in place; the frame is complete.
    Rebuilt,
    /// Nothing was queued, so only another trigger can owe a frame.
    NoBuildNeeded,
    /// A queued scope cannot re-declare itself; only the full build reaches it.
    NeedsFullBuild,
}

impl Reconciler {
    #[doc(hidden)]
    pub fn set_scroll_elastic(&mut self, id: NodeId, elastic: bool) {
        if let Some(node) = self.node_mut(id) {
            node.element.layout.scroll_elastic = elastic;
        }
    }

    pub fn new() -> Self {
        Self {
            signals: Default::default(),
            task_mounts: Rc::default(),
            events: Rc::default(),
            scroll_operations: Default::default(),
            id_scrolls: Default::default(),
            clipboard_reads: Default::default(),
            clipboard_writes: Default::default(),
            focus_requests: Default::default(),
            runtime: Rc::new(()),
            layout_revision: 0,
            layout_clean_revision: Cell::new(0),
            virtual_layout_clean_revision: Cell::new(0),
            #[cfg(test)]
            layout_pending_scans: Cell::new(0),
            #[cfg(test)]
            virtual_layout_pending_scans: Cell::new(0),
            virtual_pins: Vec::new(),
            entering: FastMap::default(),
            leaving: FastMap::default(),
            paint_children: FastMap::default(),
            outgoing_roots: SmallVec::new(),
            arena: ElementArena::new(),
            nodes_by_id: FastMap::default(),
            scroll_candidates: Vec::new(),
            editor_nodes: Vec::new(),
            #[cfg(test)]
            node_id_fallbacks: Cell::new(0),
            scopes: FastMap::default(),
            lazy_receivers: FastMap::default(),
            lazy_boundaries: FastMap::default(),
            regions: OutputRegions::default(),
            region_placements: FastMap::default(),
            region_placement_keys: FastMap::default(),
            focus_members: FastMap::default(),
            #[cfg(test)]
            region_placement_fallbacks: Cell::new(0),
            popups: FastMap::default(),
            promoted: FastMap::default(),
            next_promotion: 0,
            panel_surfaces: false,
            output_bounds: None,
            platform_panels: Vec::new(),
            panel_presentation: FastMap::default(),
            receivers: FastMap::default(),
            projections: Vec::new(),
            retired_scopes: Vec::new(),
            root: None,
            root_reads: Vec::new(),
            resources: std::rc::Rc::default(),
            retired_resources: FastMap::default(),
            held: Vec::new(),
            paint_resets: Vec::new(),
            text_resets: Vec::new(),
            layout_resets: Vec::new(),
            paint_folded: false,
            tree: ElementTree::new(),
            pending_build_scopes: crate::foundation::collections::FastSet::default(),
            force_full_build: false,
            mounted: Vec::new(),
            style_mounts: Vec::new(),
            style_frame: None,
            style_tree: None,
        }
    }

    pub(crate) fn layout_identity(&self) -> std::rc::Weak<()> {
        Rc::downgrade(&self.runtime)
    }

    pub(crate) fn layout_revision(&self) -> u64 {
        self.layout_revision
    }

    fn mark_layout_revision(&mut self) {
        self.layout_revision = self.layout_revision.wrapping_add(1);
    }

    pub(crate) fn mark_layout_clean(&self) {
        let revision = self.layout_revision;
        self.layout_clean_revision.set(revision);
        self.virtual_layout_clean_revision.set(revision);
    }

    pub(crate) fn find_node_by_id(&self, id: Id) -> Option<NodeId> {
        if let Some(found) = self.nodes_by_id.get(&id).copied()
            && self.node(found).is_some_and(|node| {
                node.route == id
                    || node
                        .style
                        .as_ref()
                        .is_some_and(|facts| facts.node_id == Some(id))
            })
        {
            return Some(found);
        }
        #[cfg(test)]
        self.node_id_fallbacks.set(self.node_id_fallbacks.get() + 1);
        self.arena().iter().find_map(|node| {
            (node.route == id
                || node
                    .style
                    .as_ref()
                    .is_some_and(|facts| facts.node_id == Some(id)))
            .then_some(node.id)
        })
    }

    fn rebuild_node_id_index(&mut self) {
        let mut nodes = FastMap::default();
        for node in self.arena.iter() {
            nodes.entry(node.route).or_insert(node.id);
            if let Some(id) = node.style.as_ref().and_then(|facts| facts.node_id) {
                nodes.entry(id).or_insert(node.id);
            }
        }
        self.nodes_by_id = nodes;
    }

    fn rebuild_region_placements(&mut self) {
        let mut placements = FastMap::default();
        let mut keys = FastMap::default();
        for (parent, receiver) in &self.receivers {
            if self.within_held(*parent) || self.arena.get(*parent).is_none() {
                continue;
            }
            let mut position = 0;
            self.index_region_items(
                &receiver.items,
                *parent,
                &mut position,
                &mut placements,
                &mut keys,
            );
        }
        self.region_placements = placements;
        self.region_placement_keys = keys;
    }

    fn refresh_region_placements_for_parent(&mut self, parent: NodeId) {
        if let Some(regions) = self.region_placement_keys.remove(&parent) {
            for region in regions {
                self.region_placements.remove(&region);
            }
        }
        if self.within_held(parent) || self.arena.get(parent).is_none() {
            return;
        }
        let Some(receiver) = self.receivers.get(&parent) else {
            return;
        };
        let mut placements = FastMap::default();
        let mut keys = FastMap::default();
        let mut position = 0;
        self.index_region_items(
            &receiver.items,
            parent,
            &mut position,
            &mut placements,
            &mut keys,
        );
        self.region_placements.extend(placements);
        self.region_placement_keys.extend(keys);
    }

    fn index_region_items(
        &self,
        items: &[OutputItem<NodeId, RegionId>],
        parent: NodeId,
        position: &mut usize,
        placements: &mut FastMap<RegionId, (NodeId, usize)>,
        keys: &mut FastMap<NodeId, SmallVec<[RegionId; 8]>>,
    ) {
        for item in items {
            match item {
                OutputItem::Element(_) => *position += 1,
                OutputItem::Inline(_) => {}
                OutputItem::Region(region) => {
                    if !placements.contains_key(region) {
                        placements.insert(*region, (parent, *position));
                        keys.entry(parent).or_default().push(*region);
                    }
                    if let Some(items) = self.regions.items(*region) {
                        self.index_region_items(items, parent, position, placements, keys);
                    }
                }
            }
        }
    }

    fn rebuild_frame_indexes(&mut self) {
        self.scroll_candidates.clear();
        self.editor_nodes.clear();
        let Some(root) = self.root else {
            return;
        };
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            let Some(node) = self.arena.get(id) else {
                continue;
            };
            let editor = node
                .element
                .content
                .as_ref()
                .and_then(|content| content.editor())
                .is_some();
            if editor {
                self.editor_nodes.push(id);
            }
            if editor || node.element.layout.clip.is_scroll_container() {
                self.scroll_candidates.push(id);
            }
            pending.extend(node.children.iter().rev().copied());
        }
    }

    fn rebuild_lazy_indexes(&mut self) {
        self.lazy_receivers.clear();
        self.lazy_boundaries.clear();
        for scope in self.scopes.values() {
            if scope.kind == ScopeKind::LazyContent {
                let entry = self.lazy_receivers.entry(scope.parent).or_default();
                match entry {
                    Some(_) => *entry = None,
                    None => *entry = Some(scope.path),
                }
            }
            if scope.lazy.is_some()
                && let Some(root) = self.regions.root(scope.output)
            {
                self.lazy_boundaries.insert(root, scope.path);
            }
        }
    }

    fn rebuild_projections(&mut self) {
        let mut projections = Vec::new();
        for (parent, receiver) in &self.receivers {
            if self.within_held(*parent) {
                continue;
            }
            self.regions.collect_projections(
                &receiver.items,
                &receiver.projections,
                *parent,
                receiver
                    .paragraph
                    .as_ref()
                    .map_or(0, |paragraph| paragraph.span_count()),
                &mut projections,
            );
        }
        self.projections = projections;
    }

    /// Engine-owned or editor-backed scroll candidates in live-tree preorder.
    #[doc(hidden)]
    pub fn scroll_candidates(&self) -> &[NodeId] {
        &self.scroll_candidates
    }

    /// Mounted editable nodes in live-tree preorder.
    #[doc(hidden)]
    pub fn editor_nodes(&self) -> &[NodeId] {
        &self.editor_nodes
    }

    #[doc(hidden)]
    pub fn set_panel_surfaces(&mut self, enabled: bool) {
        if self.panel_surfaces == enabled {
            return;
        }
        self.panel_surfaces = enabled;
        self.invalidate_layout();
    }

    pub(crate) fn panel_surfaces(&self) -> bool {
        self.panel_surfaces
    }

    pub(crate) fn output_bounds(&self) -> Option<Rect> {
        self.output_bounds
    }

    #[doc(hidden)]
    pub fn set_output_bounds(&mut self, bounds: Option<Rect>) {
        if self.output_bounds == bounds {
            return;
        }
        self.output_bounds = bounds;
        self.invalidate_layout();
    }

    #[doc(hidden)]
    pub fn platform_panels(&self) -> &[crate::layout::PlatformPanel] {
        &self.platform_panels
    }

    pub(crate) fn clear_platform_panels(&mut self) {
        self.platform_panels.clear();
    }

    pub(crate) fn record_platform_panel(&mut self, panel: crate::layout::PlatformPanel) {
        self.platform_panels.push(panel);
    }

    #[doc(hidden)]
    pub fn panel_parent(&self, node: NodeId) -> Option<NodeId> {
        let mut current = self.node(node)?.parent;
        while let Some(ancestor) = current {
            if self
                .platform_panels
                .iter()
                .any(|panel| panel.node == ancestor)
            {
                return Some(ancestor);
            }
            current = self.node(ancestor)?.parent;
        }
        None
    }

    #[doc(hidden)]
    pub fn set_panel_presentation(&mut self, node: NodeId, platform: bool) {
        if self.panel_presentation.insert(node, platform) != Some(platform) {
            self.invalidate_layout();
        }
    }

    #[doc(hidden)]
    pub fn panel_on_platform(&self, node: NodeId) -> bool {
        self.panel_presentation.get(&node) == Some(&true)
    }

    pub(crate) fn panel_surface_refused(&self, node: NodeId) -> bool {
        self.panel_presentation.get(&node) == Some(&false)
    }

    pub(crate) fn paint_in_parent(&self, node: NodeId) -> bool {
        self.paint_in_surface(node, None)
    }

    pub(crate) fn paint_in_surface(&self, node: NodeId, surface: Option<NodeId>) -> bool {
        let has_surface = self.platform_panels.iter().any(|panel| panel.node == node)
            && !self.panel_surface_refused(node);
        !has_surface && crate::layout::panel_host(self, node) == surface
    }

    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    #[doc(hidden)]
    pub fn attach_tasks(&self, parent: crate::TaskScope) {
        self.task_mounts.attach(parent);
    }

    #[doc(hidden)]
    pub fn prepare_build(&self, cx: &mut Cx<'_>) {
        cx.attach_task_mounts(Rc::clone(&self.task_mounts));
        cx.attach_events(Rc::clone(&self.events));
        let mut binding = self.signals.borrow_mut();
        match cx.signals() {
            Some(store) => {
                if !binding
                    .as_ref()
                    .is_some_and(|binding| binding.matches(store))
                {
                    let reattached = binding.is_some();
                    *binding = Some(crate::reactive::signal::TreeSubscription::new(
                        store.clone(),
                    ));
                    if reattached && let Some(binding) = binding.as_ref() {
                        store.borrow_mut().invalidate_build(binding.tree());
                    }
                }
                if let Some(binding) = binding.as_ref() {
                    cx.bind_signal_tree(binding.tree());
                }
            }
            None => *binding = None,
        }
    }

    #[doc(hidden)]
    pub fn has_pending_build(&self) -> bool {
        !self.pending_build_scopes.is_empty()
            || self.has_changed_external_dependencies()
            || self
                .signals
                .borrow()
                .as_ref()
                .is_some_and(|binding| binding.changed())
    }

    #[doc(hidden)]
    pub fn invalidate_build(&mut self) {
        self.force_full_build = true;
        self.pending_build_scopes.insert(ROOT_SCOPE);
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!("[phase] full_invalidations=1");
        }
    }

    fn has_changed_external_dependencies(&self) -> bool {
        self.root_reads
            .iter()
            .chain(self.scopes.values().flat_map(|scope| scope.own_deps.iter()))
            .any(|dep| matches!(dep, crate::Dep::External(stamp) if stamp.has_changed()))
    }

    /// Queue only external readers; a host publication need not rebuild other trees.
    pub fn invalidate_external_dependencies(&mut self) -> bool {
        let before = self.pending_build_scopes.len();
        let root_changed = self
            .root_reads
            .iter()
            .any(|dep| matches!(dep, crate::Dep::External(stamp) if stamp.has_changed()));
        if root_changed {
            self.pending_build_scopes.insert(ROOT_SCOPE);
        }
        let readers = self
            .scopes
            .values()
            .filter_map(|scope| {
                scope
                    .own_deps
                    .iter()
                    .any(|dep| matches!(dep, crate::Dep::External(stamp) if stamp.has_changed()))
                    .then_some(scope.path)
            })
            .collect::<SmallVec<[Id; 4]>>();
        self.pending_build_scopes.extend(readers.iter().copied());
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!(
                "[phase] external_readers_invalidated={} root={} scopes={}",
                self.pending_build_scopes.len() - before,
                root_changed,
                readers.len()
            );
        }
        root_changed || !readers.is_empty()
    }

    #[doc(hidden)]
    pub fn has_pending_style(&self) -> bool {
        self.signals
            .borrow()
            .as_ref()
            .is_some_and(|binding| binding.style_changed())
    }

    #[doc(hidden)]
    pub fn has_component_motion(&self, anim: &crate::AnimStore, now: f64) -> bool {
        use crate::reactive::memo::Dep;

        self.root_reads
            .iter()
            .chain(self.scopes.values().flat_map(|scope| scope.own_deps.iter()))
            .any(|dep| match dep {
                Dep::Age { .. } | Dep::Now(_) => true,
                Dep::Anim { id, .. }
                | Dep::AnimColour { id, .. }
                | Dep::AnimStops { id, .. }
                | Dep::Value { id, .. }
                | Dep::Status { id, .. } => {
                    anim.status(*id, now).is_some_and(|status| !status.settled)
                        || anim.spring_live(*id)
                }
                _ => false,
            })
    }

    fn take_signal_build(&self) -> crate::reactive::signal::BuildInvalidation {
        self.signals
            .borrow()
            .as_ref()
            .map(|binding| binding.take_build())
            .unwrap_or_default()
    }

    fn subscribe_signals(&self) {
        if let Some(binding) = self.signals.borrow().as_ref() {
            binding.subscribe(
                std::iter::once((
                    crate::tree::template::ROOT_SCOPE,
                    self.root_reads.as_slice(),
                ))
                .chain(
                    self.scopes
                        .values()
                        .map(|scope| (scope.path, scope.deps.as_slice())),
                ),
            );
        }
    }

    pub(crate) fn tasks_for(&self, current: NodeId) -> crate::TaskScope {
        self.node(current)
            .filter(|_| !self.within_held(current) && self.popup_allows(current))
            .map_or_else(crate::TaskScope::closed, |node| {
                self.task_mounts.scope(node.owner)
            })
    }

    pub(crate) fn read_clipboard_text(&self) -> crate::input::clipboard::ClipboardRead {
        let (operation, read) = crate::input::clipboard::ClipboardReadOperation::new();
        self.clipboard_reads.borrow_mut().push(operation);
        read
    }

    #[doc(hidden)]
    pub fn take_clipboard_reads(&self) -> Vec<crate::input::clipboard::ClipboardReadOperation> {
        std::mem::take(&mut self.clipboard_reads.borrow_mut())
    }

    pub(crate) fn write_clipboard(&self, content: crate::input::clipboard::ClipboardContent) {
        self.clipboard_writes.borrow_mut().push(content);
    }

    #[doc(hidden)]
    pub fn take_clipboard_writes(&self) -> Vec<crate::input::clipboard::ClipboardContent> {
        std::mem::take(&mut self.clipboard_writes.borrow_mut())
    }

    /// Resolve a live attachment within this retained runtime.
    pub fn resolve(
        &self,
        reference: &crate::tree::reference::ElementRef,
    ) -> Result<NodeId, crate::tree::reference::TargetError> {
        reference.resolve(&self.runtime)
    }

    pub(crate) fn resolve_request(
        &self,
        target: &crate::tree::reference::TargetRequest,
    ) -> Result<NodeId, crate::tree::reference::TargetError> {
        target.resolve(&self.runtime)
    }

    pub(crate) fn capture_target(
        &self,
        reference: &crate::tree::reference::ElementRef,
    ) -> Result<crate::tree::reference::MountedTarget, crate::tree::reference::TargetError> {
        reference.capture_mounted(&self.runtime)
    }

    pub(crate) fn resolve_target(
        &self,
        target: &crate::tree::reference::MountedTarget,
    ) -> Result<NodeId, crate::tree::reference::TargetError> {
        target.resolve(&self.runtime)
    }

    pub(crate) fn scroll_to(
        &self,
        target: &crate::tree::reference::ElementRef,
        options: crate::input::scroll::ScrollToOptions,
    ) -> crate::input::scroll::ScrollRequest {
        let (operation, request) = crate::input::scroll::request::ScrollOperation::new(
            target.capture(&self.runtime),
            options,
        );
        self.scroll_operations.borrow_mut().push(operation);
        request
    }

    pub(crate) fn scroll_to_key(
        &self,
        target: &crate::ElementRef,
        generation: crate::CollectionGeneration,
        key: Id,
        alignment: crate::input::scroll::ScrollAlignment,
        behavior: crate::input::scroll::ScrollBehavior,
    ) -> crate::input::scroll::ScrollRequest {
        let (operation, request) = crate::input::scroll::request::ScrollOperation::new(
            target.capture(&self.runtime),
            crate::input::scroll::ScrollToOptions {
                behavior,
                ..Default::default()
            },
        );
        self.scroll_operations
            .borrow_mut()
            .push(operation.collection(generation, key, alignment));
        request
    }

    #[doc(hidden)]
    pub fn collection_key_geometry(
        &self,
        root: NodeId,
        generation: &crate::CollectionGeneration,
        identity: Id,
    ) -> Result<(crate::Rect, crate::Size), crate::input::scroll::ScrollError> {
        use crate::input::scroll::ScrollError;
        let lazy = self
            .scopes
            .values()
            .find_map(|scope| {
                (self.regions.root(scope.output) == Some(root))
                    .then_some(scope.lazy.as_ref())
                    .flatten()
            })
            .ok_or(ScrollError::CollectionChanged)?;
        if lazy.declaration.generation() != Some(generation) {
            return Err(ScrollError::CollectionChanged);
        }
        let node = self.node(root).ok_or(ScrollError::KeyUnavailable)?;
        let geometry = &node.element.state.layout;
        let inset = geometry.used_inset;
        let size = crate::Size::new(
            (geometry.border_box.size.w - inset.left - inset.right).max(0.0),
            (geometry.border_box.size.h - inset.top - inset.bottom).max(0.0),
        );
        let rectangle = lazy
            .effective()
            .key_rectangle(identity, size)
            .ok_or(ScrollError::KeyUnavailable)?;
        let extent = lazy
            .content
            .plan
            .as_ref()
            .ok_or(ScrollError::InvalidGeometry)?
            .extent;
        crate::view::lazy::validate_rectangle(rectangle, extent)
            .map_err(|_| ScrollError::InvalidGeometry)?;
        Ok((rectangle, size))
    }

    #[doc(hidden)]
    pub fn collection_generation(&self, root: NodeId) -> Option<&crate::CollectionGeneration> {
        self.scopes.values().find_map(|scope| {
            (self.regions.root(scope.output) == Some(root))
                .then(|| scope.lazy.as_ref()?.declaration.generation())
                .flatten()
        })
    }

    fn collection_boundary(&self, root: NodeId) -> Option<&crate::view::lazy::LazyBoundary> {
        self.scopes.values().find_map(|scope| {
            (self.regions.root(scope.output) == Some(root))
                .then_some(scope.lazy.as_ref())
                .flatten()
        })
    }

    /// The geometry and surface placement of one collection root.
    pub(crate) fn collection_snapshot_root(&self, root: NodeId) -> Option<CollectionSnapshot> {
        let lazy = self.collection_boundary(root)?;
        let generation = lazy.declaration.generation()?.clone();
        let node = self.node(root)?;
        let layout = &node.element.state.layout;
        let inset = layout.used_inset;
        let viewport = crate::Size::new(
            (layout.border_box.size.w - inset.left - inset.right).max(0.0),
            (layout.border_box.size.h - inset.top - inset.bottom).max(0.0),
        );
        let scroll = node.element.layout.scroll;
        let origin = Point::new(
            layout.border_box.origin.x + inset.left - scroll.x,
            layout.border_box.origin.y + inset.top - scroll.y,
        );
        Some(CollectionSnapshot {
            root,
            generation,
            focus_mode: lazy.effective().focus_mode(),
            viewport,
            origin,
            declaration: lazy.effective().clone(),
        })
    }

    /// The nearest collection containing `node`, with the key of its slot.
    pub(crate) fn collection_snapshot(&self, node: NodeId) -> Option<(CollectionSnapshot, Id)> {
        let mut current = Some(node);
        let mut key = None;
        while let Some(id) = current {
            let node = self.node(id)?;
            match node.element.virtual_layout {
                Some(
                    crate::view::lazy::VirtualLayout::Slot(identity, _)
                    | crate::view::lazy::VirtualLayout::MeasuredSlot(identity, _),
                ) if key.is_none() => key = Some(identity),
                Some(crate::view::lazy::VirtualLayout::Extent(_)) => {
                    let key = key?;
                    let snapshot = self.collection_snapshot_root(node.parent?)?;
                    snapshot.position(key)?;
                    return Some((snapshot, key));
                }
                _ => {}
            }
            current = node.parent;
        }
        None
    }

    /// The live slot hosting `key`, when the collection has realized it.
    pub(crate) fn collection_slot(&self, root: NodeId, key: Id) -> Option<NodeId> {
        self.nodes()
            .find(|node| {
                !node.held
                    && self.element_within(node.id, root)
                    && matches!(
                        node.element.virtual_layout,
                        Some(
                            crate::view::lazy::VirtualLayout::Slot(identity, _)
                                | crate::view::lazy::VirtualLayout::MeasuredSlot(identity, _)
                        ) if identity == key
                    )
            })
            .map(|node| node.id)
    }

    /// Scroll a collection root to one key without an author reference.
    pub(crate) fn scroll_node_to_key(
        &self,
        root: NodeId,
        generation: crate::CollectionGeneration,
        key: Id,
        alignment: crate::input::scroll::ScrollAlignment,
        behavior: crate::input::scroll::ScrollBehavior,
    ) {
        let (operation, _request) = crate::input::scroll::request::ScrollOperation::new_node(
            root,
            crate::input::scroll::ScrollToOptions {
                behavior,
                ..Default::default()
            },
        );
        self.scroll_operations
            .borrow_mut()
            .push(operation.collection(generation, key, alignment));
    }

    /// Queue a handler's scroll request against an author `Id`.
    ///
    /// A control such as a scrollbar names the scroller it drives instead of holding a
    /// bound reference, so the request travels the same path as `Cx::set_scroll` and is
    /// resolved by declaration id when the frame applies it.
    pub(crate) fn scroll_to_id(&self, id: Id, options: crate::input::scroll::ScrollToOptions) {
        self.id_scrolls
            .borrow_mut()
            .push(crate::cx::ScrollRequest { id, options });
    }

    /// Queue focus against this mount, so replacement cannot inherit the request.
    pub(crate) fn request_focus(&self, target: &crate::tree::reference::ElementRef) {
        let Ok(target) = target.capture_mounted(&self.runtime) else {
            // Detached or ambiguous targets cannot receive an event-time request.
            return;
        };
        self.focus_requests.borrow_mut().push(target);
    }

    #[doc(hidden)]
    pub fn take_focus_requests(&self) -> Vec<NodeId> {
        std::mem::take(&mut *self.focus_requests.borrow_mut())
            .into_iter()
            // Stale or rebound mounts must not redirect an earlier focus request.
            .filter_map(|target| target.resolve(&self.runtime).ok())
            .filter(|target| self.node(*target).is_some_and(|node| !node.held))
            .collect()
    }

    #[doc(hidden)]
    pub fn take_scroll_operations(&self) -> Vec<crate::input::scroll::request::ScrollOperation> {
        std::mem::take(&mut self.scroll_operations.borrow_mut())
    }

    #[doc(hidden)]
    pub fn take_id_scrolls(&self) -> Vec<crate::cx::ScrollRequest> {
        std::mem::take(&mut self.id_scrolls.borrow_mut())
    }

    #[doc(hidden)]
    pub fn has_scroll_operations(&self) -> bool {
        !self.scroll_operations.borrow().is_empty() || !self.id_scrolls.borrow().is_empty()
    }

    #[doc(hidden)]
    pub fn retired_resources(
        &self,
    ) -> impl Iterator<Item = (NodeId, &std::rc::Rc<ResourceSnapshot>)> {
        self.retired_resources
            .iter()
            .map(|(node, snapshot)| (*node, snapshot))
    }

    /// Borrow the committed scope, element and projection relations without rebuilding.
    pub fn inspect(&self) -> crate::tree::inspect::Inspector<'_> {
        crate::tree::inspect::Inspector::new(
            self.root,
            &self.arena,
            &self.scopes,
            &self.projections,
            &self.regions,
        )
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.arena.get(id)
    }

    /// Whether this node can take input at all.
    ///
    /// Popup and modal policy answer first; disabled is then inherited like a
    /// disabled fieldset, so no descendant can re-enable itself under an inert
    /// ancestor. Held nodes are out too: the pointer belongs to the promoted
    /// surface that holds them.
    pub(crate) fn accepts_input(&self, element: NodeId) -> bool {
        if !self.input_allows(element) {
            return false;
        }
        let mut current = Some(element);
        while let Some(id) = current {
            let Some(node) = self.node(id) else {
                return false;
            };
            if node.held || node.is_disabled() {
                return false;
            }
            current = node.parent;
        }
        true
    }

    /// Drop geometry caches while preserving mounted state and element identity.
    pub fn invalidate_layout(&mut self) {
        for scope in self.scopes.values_mut() {
            if let Some(lazy) = &mut scope.lazy {
                lazy.measurements_invalid = true;
            }
        }
        self.invalidate_viewport();
    }

    /// A changed viewport invalidates boxes; collection width and scale govern measurements.
    #[doc(hidden)]
    pub fn invalidate_viewport(&mut self) {
        self.mark_layout_revision();
        let ids: Vec<_> = self.nodes().map(|node| node.id).collect();
        for id in ids {
            if let Some(node) = self.arena.get_mut(id) {
                node.element.state.layout.dirty = true;
                node.element.state.layout.last_measure = None;
            }
        }
    }

    pub fn has_pending_layout(&self) -> bool {
        // Dirty transitions advance the revision; a full solve closes it after clearing flags.
        if self.layout_clean_revision.get() == self.layout_revision {
            return false;
        }
        #[cfg(test)]
        self.layout_pending_scans
            .set(self.layout_pending_scans.get() + 1);
        let pending = self.nodes().any(|node| {
            if !node.element.state.layout.dirty || self.within_held(node.id) {
                return false;
            }
            let mut ancestor = node.parent;
            while let Some(parent) = ancestor.and_then(|parent| self.node(parent)) {
                if matches!(
                    parent.element.virtual_layout,
                    Some(crate::view::lazy::VirtualLayout::Extent(_))
                ) {
                    return false;
                }
                ancestor = parent.parent;
            }
            true
        });
        if !pending {
            self.layout_clean_revision.set(self.layout_revision);
        }
        pending
    }

    /// Local virtual slot work owes an update even when parent exports stay clean.
    #[doc(hidden)]
    pub fn has_pending_virtual_layout(&self) -> bool {
        !self.pending_virtual_layout_nodes().is_empty()
    }

    fn pending_virtual_layout_nodes(&self) -> SmallVec<[NodeId; 16]> {
        // Partial slot solves leave the revision open, so this cache only closes after a scan.
        if self.virtual_layout_clean_revision.get() == self.layout_revision {
            return SmallVec::new();
        }
        if !self.has_lazy_viewports() {
            self.virtual_layout_clean_revision.set(self.layout_revision);
            return SmallVec::new();
        }
        #[cfg(test)]
        self.virtual_layout_pending_scans
            .set(self.virtual_layout_pending_scans.get() + 1);
        let pending: SmallVec<[NodeId; 16]> = self
            .nodes()
            .filter(|node| node.element.state.layout.dirty && !self.within_held(node.id))
            .map(|node| node.id)
            .collect();
        if pending.is_empty() {
            self.virtual_layout_clean_revision.set(self.layout_revision);
        }
        pending
    }

    pub fn editor(&self, id: NodeId) -> Option<crate::input::edit::Editor> {
        if !self.accepts_input(id) {
            return None;
        }
        let node = self.node(id)?;
        if node.element.paint.hidden {
            return None;
        }
        node.element.content.as_ref()?.editor()
    }

    pub fn embedded_target(&self, id: NodeId) -> Option<&crate::input::embedded::EmbeddedTarget> {
        self.accepts_input(id)
            .then(|| self.node(id)?.element.interaction.embedded.as_ref())
            .flatten()
    }

    #[doc(hidden)]
    pub fn take_embedded_clipboard_writes(&self) -> Vec<crate::input::clipboard::ClipboardContent> {
        let mut writes = Vec::new();
        for target in self
            .nodes()
            .filter_map(|node| node.element.interaction.embedded.as_ref())
        {
            while let Some(content) = target.0.take_clipboard_write() {
                writes.push(content);
            }
        }
        writes
    }

    /// Fold editing models into content before layout, including kept subtrees.
    pub fn sync_editors(&mut self, focused: Option<NodeId>) -> crate::ContentChanges {
        let mut combined = crate::ContentChanges::empty();
        let ids: Vec<_> = self
            .nodes()
            .filter(|node| !node.held)
            .map(|node| node.id)
            .collect();
        for id in ids {
            let editor = self.editor(id);
            if let Some(editor) = &editor {
                editor.set_focused(focused == Some(id));
            } else if let Some(editor) = self
                .node(id)
                .and_then(|node| node.element.content.as_ref())
                .and_then(|content| content.editor())
            {
                editor.set_focused(false);
            }
            let changes = self
                .arena
                .get_mut(id)
                .and_then(|node| node.element.content.as_mut())
                .map_or_else(crate::ContentChanges::empty, |content| content.sync_state());
            if changes.needs_layout() {
                self.invalidate_layout_node(id);
            }
            combined |= changes;
        }
        combined
    }

    /// Whether `id` is the root of a retained generation.
    ///
    /// A generation's descendants share its resources, so paint only has to switch scope at
    /// this boundary and can carry the scope down from there.
    pub(crate) fn is_outgoing_root(&self, id: NodeId) -> bool {
        self.retired_resources.contains_key(&id)
    }

    /// Whether this subtree still owns retained paint output.
    pub(crate) fn has_retained_descendant(&self, id: NodeId) -> bool {
        let mut stack: SmallVec<[NodeId; 8]> = self.paint_children(id).iter().copied().collect();
        while let Some(current) = stack.pop() {
            let Some(node) = self.arena.get(current) else {
                continue;
            };
            if node.held {
                return true;
            }
            stack.extend(self.paint_children(current).iter().copied());
        }
        false
    }

    pub(crate) fn paint_children(&self, id: NodeId) -> &[NodeId] {
        self.paint_children
            .get(&id)
            .map(|children| children.as_slice())
            .or_else(|| self.arena.get(id).map(|node| node.children.as_slice()))
            .unwrap_or_default()
    }

    pub(crate) fn paint_roots(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.root
            .into_iter()
            .chain(self.outgoing_roots.iter().copied())
    }

    fn has_stage_classes(classes: &crate::view::StageClasses) -> bool {
        !classes.from.is_empty() || !classes.active.is_empty() || !classes.to.is_empty()
    }

    pub(crate) fn within_held(&self, id: NodeId) -> bool {
        let mut current = Some(id);
        while let Some(id) = current {
            let Some(node) = self.arena.get(id) else {
                return false;
            };
            if node.held {
                return true;
            }
            current = node.parent;
        }
        false
    }

    fn has_leaving_descendant(&self, id: NodeId) -> bool {
        let mut stack: SmallVec<[NodeId; 8]> = self.paint_children(id).iter().copied().collect();
        while let Some(current) = stack.pop() {
            if self.leaving.contains_key(&current) {
                return true;
            }
            stack.extend(self.paint_children(current).iter().copied());
        }
        false
    }

    fn leave_stage(&self, id: NodeId, cx: &Cx<'_>) -> Option<LeaveStage> {
        let node = self.arena.get(id)?;
        let classes = node.element.transition_classes.as_ref()?.leave.clone();
        if !Self::has_stage_classes(&classes) {
            return None;
        }
        if self
            .style_tree
            .as_ref()
            .is_some_and(|tree| !tree.contains(id))
        {
            return None;
        }
        let tree = self.style_tree.clone().unwrap_or_else(|| {
            crate::style::StyleTree::new(self.arena.iter().filter(|node| !node.held).map(|node| {
                let mut facts = node.style.clone().unwrap_or_default();
                for class in &node.element.state.runtime_classes {
                    facts.set_class(*class, true);
                }
                crate::style::StyleTreeNode {
                    id: node.id,
                    parent: node.parent,
                    children: node
                        .children
                        .iter()
                        .copied()
                        .filter(|id| self.arena.get(*id).is_some_and(|node| !node.held))
                        .collect(),
                    facts,
                    state: node
                        .style_record
                        .as_ref()
                        .map(|record| record.state)
                        .unwrap_or_default(),
                }
            }))
        });
        let parent = node
            .parent
            .and_then(|parent| self.arena.get(parent))
            .and_then(|parent| parent.style_record.as_ref())
            .map(|record| std::rc::Rc::clone(&record.resolved));
        Some(LeaveStage {
            classes,
            owner: std::rc::Rc::new(()),
            phase: LeavePhase::Start(None),
            tree,
            state: node
                .style_record
                .as_ref()
                .map(|record| record.state)
                .unwrap_or_default(),
            env: node.env.clone().or_else(|| cx.style_env().cloned()),
            parent,
        })
    }

    fn resolve_leave_tree(&mut self, id: NodeId, cx: &Cx<'_>) {
        let Some(stage) = self.leaving.get(&id) else {
            return;
        };
        let mut tree = stage.tree.clone();
        let state = stage.state;
        let env = stage.env.clone();
        let parent = stage.parent.clone();
        let mut pending = vec![id];
        while let Some(current) = pending.pop() {
            let Some(node) = self.arena.get(current) else {
                continue;
            };
            let mut facts = node.style.clone().unwrap_or_default();
            for class in &node.element.state.runtime_classes {
                facts.set_class(*class, true);
            }
            tree.update_facts(current, facts);
            pending.extend(node.children.iter().copied());
        }
        let mut stack = vec![(id, state, parent, env, true)];
        while let Some((current, state, parent, env, is_root)) = stack.pop() {
            let Some(node) = self.arena.get(current) else {
                continue;
            };
            let effective_state = if is_root {
                state
            } else {
                node.style_record
                    .as_ref()
                    .map(|record| record.state)
                    .unwrap_or(state)
            };
            let effective_env = node.env.clone().or(env);
            let inputs = node.inputs.clone();
            let authored = node.element.authored_style();
            let formatting = node.formatting;
            let inline = node.decl.clone();
            let needs = node.element.style_needs();
            let parts = node
                .element
                .content
                .as_ref()
                .map_or(&[][..], |content| content.style_parts());
            let selector_reads = crate::style::SelectorReads::default();
            let Some(element) = tree.element(current, &selector_reads) else {
                continue;
            };
            let mut reads = Vec::new();
            let mut input_reads = Vec::new();
            let mut sink = crate::style::StyleSink::default();
            let viewport =
                crate::foundation::geom::Size::new(cx.width() as f32, cx.height() as f32);
            let resolved = cx.style_resolver().map(|resolver| {
                resolver.style(
                    crate::style::StyleInput {
                        parts,
                        formatting,
                        authored: &authored,
                        inputs: &inputs,
                        input_reads: &mut input_reads,
                        element,
                        env: effective_env.as_ref(),
                        reads: &mut reads,
                        viewport,
                        parent: parent.as_ref(),
                        needs,
                    },
                    &mut sink,
                )
            });
            let children = if let Some(node) = self.arena.get_mut(current) {
                node.element.reset_to_inline();
                crate::style::lower(&mut node.element, &sink);
                node.element.overlay_inline_text();
                if let Some(inline) = &inline {
                    apply_view_decl(&mut node.element, inline);
                }
                node.element.settle_content(&sink, inline.as_ref());
                node.style_record = resolved.map(|resolved| crate::style::StyleRecord {
                    selectors: selector_reads.finish(),
                    formatting,
                    inputs: SmallVec::new(),
                    resolved,
                    parent,
                    state: effective_state,
                    providers: SmallVec::new(),
                    lowered: sink,
                });
                node.children.clone()
            } else {
                continue;
            };
            let resolved_parent = self
                .arena
                .get(current)
                .and_then(|node| node.style_record.as_ref())
                .map(|record| std::rc::Rc::clone(&record.resolved));
            for child in children.into_iter().rev() {
                stack.push((
                    child,
                    effective_state,
                    resolved_parent.clone(),
                    effective_env.clone(),
                    false,
                ));
            }
        }
    }

    fn sync_paint_children(&mut self, id: NodeId) {
        let Some(previous) = self.paint_children.remove(&id) else {
            return;
        };
        let Some(node) = self.arena.get(id) else {
            return;
        };
        let live = node.children.clone();
        let mut before: FastMap<NodeId, SmallVec<[NodeId; 8]>> = FastMap::default();
        let mut pending = SmallVec::<[NodeId; 8]>::new();
        for child in previous {
            if self.arena.get(child).is_some_and(|node| node.held) {
                pending.push(child);
            } else if live.contains(&child) && !pending.is_empty() {
                before.insert(child, std::mem::take(&mut pending));
            }
        }
        if before.is_empty() && pending.is_empty() {
            return;
        }
        let mut merged = SmallVec::new();
        for child in live {
            if let Some(held) = before.remove(&child) {
                merged.extend(held);
            }
            merged.push(child);
        }
        merged.extend(pending);
        self.paint_children.insert(id, merged);
    }

    /// Mutable node access for the layout and paint passes.
    pub(crate) fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.arena.get_mut(id)
    }

    /// Live nodes, held ones included, in slot order.
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.arena.iter()
    }

    /// Publish final layout without reading stale geometry during component construction.
    pub fn update_embedded_viewports(&self, scale: f32) {
        for node in self.nodes() {
            if let Some(target) = &node.element.interaction.embedded {
                let visible =
                    self.embedded_visible(node.id) && !node.element.state.clip.mask.is_empty();
                target.0.viewport(node.visual_rect(), scale, visible);
            }
        }
    }

    pub(crate) fn embedded_visible(&self, element: NodeId) -> bool {
        let mut current = Some(element);
        while let Some(id) = current {
            let Some(node) = self.node(id) else {
                return false;
            };
            if node.element.paint.hidden || node.held || !node.element.state.layout.has_box {
                return false;
            }
            current = self.visual_parent(id);
        }
        true
    }

    #[doc(hidden)]
    pub fn indications_need_frame(&self) -> bool {
        self.arena
            .iter()
            .any(|node| node.element.state.indication.needs_frame())
    }

    #[doc(hidden)]
    pub fn advance_indications(
        &self,
        now: f64,
        mut motion: impl FnMut(&Node) -> crate::reactive::anim::MotionPreference,
    ) {
        for node in self.arena.iter() {
            if node.element.interaction.indication.is_none()
                && !node.element.state.indication.needs_frame()
            {
                continue;
            }
            node.element
                .state
                .indication
                .advance(crate::IndicationFrame {
                    now,
                    size: node.element.state.visual_rect().size,
                    motion: motion(node),
                });
        }
    }

    #[doc(hidden)]
    pub fn publish_retained_resources(&mut self, cx: &Cx<'_>) {
        self.retain_resources(cx, false);
    }

    #[doc(hidden)]
    pub fn frame_dependencies_moved(&self, cx: &mut Cx<'_>) -> bool {
        cx.snapshot_moved(&self.root_reads)
            || self
                .scopes
                .values()
                .any(|scope| cx.snapshot_moved(&scope.own_deps))
    }

    /// Live nodes this frame, held ones included.
    pub fn node_count(&self) -> usize {
        self.arena.len()
    }

    /// The declaration paths of the components that built `id` or contain it, innermost first.
    ///
    /// Routed state reaches transparent components through their independent scope paths.
    pub fn component_scopes(&self, id: NodeId) -> Vec<Id> {
        let mut scopes = Vec::new();
        let mut current = self.node(id).map(|node| node.owner);
        while let Some(path) = current {
            let Some(scope) = self.scopes.get(&path) else {
                break;
            };
            if scope.kind != ScopeKind::Element {
                scopes.push(path);
            }
            current = Some(scope.parent);
        }
        scopes
    }

    pub(crate) fn arena(&self) -> &ElementArena {
        &self.arena
    }

    pub(crate) fn arena_mut(&mut self) -> &mut ElementArena {
        &mut self.arena
    }

    /// Mark `id` and every ancestor for another layout pass.
    ///
    /// A cached measurement only holds while its whole subtree is unchanged.
    fn invalidate_layout_node(&mut self, id: NodeId) {
        self.mark_layout_revision();
        let mut next = Some(id);
        while let Some(current) = next {
            let Some(node) = self.arena.get_mut(current) else {
                break;
            };
            if current != id
                && matches!(
                    node.element.virtual_layout,
                    Some(crate::view::lazy::VirtualLayout::Extent(_))
                )
            {
                break;
            }
            node.element.state.layout.dirty = true;
            next = node.parent;
        }
    }

    /// Removed subtrees awaiting the retirement pass, in retirement order.
    #[cfg(test)]
    pub(crate) fn held(&self) -> &[NodeId] {
        &self.held
    }

    /// Drop a held subtree now; returns whether it was held.
    pub(crate) fn release_held(&mut self, id: NodeId, cx: &mut Cx<'_>) -> bool {
        let Some(index) = self.held.iter().position(|held| *held == id) else {
            return false;
        };
        self.held.remove(index);
        self.retired_resources.remove(&id);
        let parent = self.arena.get(id).and_then(|node| node.parent);
        let mut pending = vec![id];
        while let Some(current) = pending.pop() {
            self.promoted.remove(&current);
            let children = self.paint_children.remove(&current);
            if let Some(node) = self.arena.get_mut(current) {
                if let Some(children) = children {
                    node.children = children;
                }
                pending.extend(node.children.iter().copied());
            }
            self.held.retain(|held| *held != current);
            self.retired_resources.remove(&current);
            self.entering.remove(&current);
            self.leaving.remove(&current);
        }
        self.outgoing_roots.retain(|root| *root != id);
        self.forget_paint_in(id);
        // 子节点先清理，避免父组件先释放子组件卸载仍需使用的状态。
        let mut stack = SmallVec::<[(NodeId, bool); 8]>::new();
        stack.push((id, false));
        while let Some((current, exiting)) = stack.pop() {
            let Some(node) = self.arena.get(current) else {
                continue;
            };
            if !exiting {
                stack.push((current, true));
                stack.extend(node.children.iter().rev().map(|child| (*child, false)));
                continue;
            }
            let mut remaining = Vec::new();
            self.receivers.remove(&current);
            for scope in std::mem::take(&mut self.retired_scopes) {
                let mut outputs = self.regions.elements(scope.output);
                let removed = outputs.contains(&current);
                outputs.retain(|output| *output != current);
                if removed && outputs.is_empty() {
                    if let Some(hooks) = scope.instance.as_ref().and_then(NodeInstance::hooks) {
                        cx.with_retired_scope(scope.path, |cx| hooks.on_unmount(cx));
                    }
                    self.regions.remove(scope.output);
                } else {
                    if removed {
                        self.regions
                            .replace(scope.output, outputs.into_iter().map(OutputItem::Element));
                    }
                    remaining.push(scope);
                }
            }
            self.retired_scopes = remaining;
        }
        let removed = self.arena.remove_subtree(id) > 0;
        if let Some(parent) = parent {
            self.sync_paint_children(parent);
        }
        if removed {
            self.rebuild_node_id_index();
            self.rebuild_region_placements();
        }
        removed
    }

    /// Queue the paint legs of a subtree that will never advance again.
    ///
    /// Generational keys keep this cleanup separate from a live replacement
    /// that occupies the same logical route.
    fn forget_paint_in(&mut self, id: NodeId) {
        let mut paint_ids: SmallVec<[Id; 8]> = SmallVec::new();
        let mut text_ids: SmallVec<[Id; 8]> = SmallVec::new();
        let mut layout_ids: SmallVec<[Id; 8]> = SmallVec::new();
        let mut stack: SmallVec<[NodeId; 8]> = SmallVec::new();
        stack.push(id);
        while let Some(current) = stack.pop() {
            let Some(node) = self.arena.get(current) else {
                continue;
            };
            if node.element.state.paint.active() {
                paint_ids.push(animation_id(node));
            }
            if node.element.state.text.active() {
                text_ids.push(animation_id(node));
            }
            if node.element.state.layout_anim.active() {
                layout_ids.push(animation_id(node));
            }
            stack.extend(node.children.iter().copied());
        }
        for animation in paint_ids {
            for property in PaintProperty::ALL {
                self.paint_resets.push((animation, property));
            }
        }
        for animation in text_ids {
            for property in TextProperty::ALL {
                self.text_resets.push((animation, property));
            }
        }
        for animation in layout_ids {
            for property in LayoutProperty::ALL {
                self.layout_resets.push((animation, property));
            }
        }
    }

    /// Advance every paint property still travelling and fold the translate they owe.
    ///
    /// Returns whether a later frame can still change the picture, which is what keeps
    /// the frame loop awake; a settled tree costs one check per node and no work.
    pub fn advance_paint(&mut self, cx: &mut Cx<'_>) -> bool {
        let _observation = cx.observe_signals();
        let _pause = cx.pause_recording();
        let retiring = !self.retired_scopes.is_empty() || !self.held.is_empty();
        let mut deferred_scopes = Vec::new();
        for scope in std::mem::take(&mut self.retired_scopes) {
            if self
                .regions
                .elements(scope.output)
                .iter()
                .any(|output| self.within_held(*output))
            {
                deferred_scopes.push(scope);
                continue;
            }
            if let Some(hooks) = scope.instance.as_ref().and_then(NodeInstance::hooks) {
                cx.with_retired_scope(scope.path, |cx| hooks.on_unmount(cx));
            }
            self.regions.remove(scope.output);
        }
        self.retired_scopes = deferred_scopes;
        while let Some(held) =
            self.held.iter().copied().find(|held| {
                !self.leaving.contains_key(held) && !self.has_leaving_descendant(*held)
            })
        {
            self.release_held(held, cx);
        }
        if retiring {
            self.retain_resources(cx, false);
        }
        let now = cx.clock();
        let mut rematch = false;
        self.entering.retain(|id, stage| {
            let Some(node) = self.arena.get_mut(*id) else {
                return false;
            };
            match &mut stage.phase {
                EnterPhase::Start(observed) => match observed {
                    Some(start) if now > *start => {
                        node.element.state.runtime_classes = stage.classes.active.clone();
                        for class in &stage.classes.to {
                            if !node.element.state.runtime_classes.contains(class) {
                                node.element.state.runtime_classes.push(*class);
                            }
                        }
                        node.restyle = crate::style::Restyle::Match;
                        stage.phase = EnterPhase::Target;
                        rematch = true;
                    }
                    None => *observed = Some(now),
                    _ => {}
                },
                EnterPhase::Target | EnterPhase::Running => {}
            }
            true
        });
        if rematch {
            self.restyle(cx);
        }
        let mut targets = Vec::new();
        self.leaving.retain(|id, stage| {
            let Some(node) = self.arena.get_mut(*id) else {
                return false;
            };
            match &mut stage.phase {
                LeavePhase::Start(observed) => match observed {
                    Some(start) if now > *start => {
                        node.element.state.runtime_classes = stage.classes.active.clone();
                        for class in &stage.classes.to {
                            if !node.element.state.runtime_classes.contains(class) {
                                node.element.state.runtime_classes.push(*class);
                            }
                        }
                        stage.phase = LeavePhase::Target;
                        targets.push(*id);
                    }
                    None => {
                        *observed = Some(now);
                    }
                    _ => {}
                },
                LeavePhase::Target | LeavePhase::Running => {}
            }
            true
        });
        for id in targets {
            self.resolve_leave_tree(id, cx);
        }
        if self
            .leaving
            .values()
            .any(|stage| matches!(stage.phase, LeavePhase::Target))
        {
            self.sync_style_paint();
        }
        let store = cx.anim_mut();
        for (animation, property) in std::mem::take(&mut self.paint_resets) {
            property.forget(store, animation);
        }
        for (animation, property) in std::mem::take(&mut self.text_resets) {
            property.forget(store, animation);
        }
        for (animation, property) in std::mem::take(&mut self.layout_resets) {
            property.forget(store, animation);
        }
        let mut travelling = false;
        let mut translate = false;
        let mut layout_animation_changed = false;
        let mut previous_text = FastMap::default();
        for node in self.arena.iter_mut() {
            if node.element.state.paint.active() {
                let animation = animation_id(node);
                node.element
                    .state
                    .paint
                    .advance_channels(store, animation, now);
                travelling |= node.element.state.paint.active();
                translate |= node
                    .element
                    .state
                    .paint
                    .spec(PaintProperty::Translate)
                    .is_some();
            }
            if node.element.state.text.active() {
                let animation = animation_id(node);
                let before = node.element.state.text.current;
                previous_text.insert(node.id, before);
                node.element.state.text.advance(store, animation, now);
                travelling |= node.element.state.text.active();
            }
            if node.element.state.layout_anim.active() {
                let animation = animation_id(node);
                let before = node.element.state.layout_anim.current.clone();
                let active = node
                    .element
                    .state
                    .layout_anim
                    .advance(store, animation, now);
                travelling |= active;
                if active || node.element.state.layout_anim.current != before {
                    node.element.state.layout.dirty = true;
                    layout_animation_changed = true;
                }
            }
        }
        if layout_animation_changed {
            self.mark_layout_revision();
        }
        let mut completed = Vec::new();
        for (id, stage) in &self.entering {
            if matches!(stage.phase, EnterPhase::Running)
                && !self.arena.iter().any(|node| {
                    node.element.state.paint.owned_by(&stage.owner)
                        || node.element.state.text.owned_by(&stage.owner)
                        || node.element.state.layout_anim.owned_by(&stage.owner)
                })
            {
                completed.push(*id);
            }
        }
        let cleanup = !completed.is_empty();
        for id in completed {
            self.entering.remove(&id);
            if let Some(node) = self.arena.get_mut(id) {
                node.element.state.runtime_classes.clear();
                node.restyle = crate::style::Restyle::Match;
            }
        }
        if cleanup {
            self.restyle(cx);
        }
        let mut released = false;
        let done: Vec<NodeId> = self
            .leaving
            .iter()
            .filter(|(_, stage)| {
                matches!(stage.phase, LeavePhase::Running)
                    && !self.arena.iter().any(|node| {
                        node.element.state.paint.owned_by(&stage.owner)
                            || node.element.state.text.owned_by(&stage.owner)
                            || node.element.state.layout_anim.owned_by(&stage.owner)
                    })
            })
            .map(|(id, _)| *id)
            .collect();
        for id in done {
            self.leaving.remove(&id);
            if self.has_leaving_descendant(id) {
                if let Some(node) = self.arena.get_mut(id) {
                    node.paint_shell = true;
                }
            } else {
                released |= self.release_held(id, cx);
            }
        }
        let shells: Vec<NodeId> = self
            .held
            .iter()
            .copied()
            .filter(|id| {
                self.arena.get(*id).is_some_and(|node| node.paint_shell)
                    && !self.leaving.contains_key(id)
                    && !self.has_leaving_descendant(*id)
            })
            .collect();
        for id in shells {
            released |= self.release_held(id, cx);
        }
        if released {
            self.retain_resources(cx, false);
        }
        let roots: SmallVec<[NodeId; 8]> = self
            .root
            .into_iter()
            .chain(self.held.iter().copied())
            .collect();
        for root in roots {
            let frozen = self
                .arena
                .get(root)
                .and_then(|node| node.frozen_style_parent.as_deref().cloned());
            self.resolve_display_style_from(root, frozen.as_ref(), &previous_text);
        }
        if translate || self.paint_folded {
            self.fold_paint_shift();
        }
        self.paint_folded = translate;
        if !self.pending_build_scopes.is_empty() && self.root.is_some() {
            return true;
        }
        travelling || cleanup || !self.entering.is_empty() || !self.leaving.is_empty()
    }

    fn resolve_display_style_from(
        &mut self,
        id: NodeId,
        parent: Option<&crate::style::DisplayStyle>,
        previous_text: &FastMap<NodeId, TextMetrics>,
    ) {
        let Some(node) = self.arena.get_mut(id) else {
            return;
        };
        let element = &mut node.element;
        let initial_font = crate::text::TextStyle::default().size;
        let target_font = element.state.text.target.size.unwrap_or(initial_font);
        let parent_display_font = parent.map_or(initial_font, |parent| parent.font);
        let parent_target_font = parent.map_or(initial_font, |parent| parent.target_font);
        let root_target_font = parent.map_or(target_font, |parent| parent.root_target_font);
        let root_font_for_font_size = parent.map_or(initial_font, |parent| parent.root_font);
        let root_target_for_font_size =
            parent.map_or(initial_font, |parent| parent.root_target_font);
        let before_text = previous_text
            .get(&id)
            .copied()
            .unwrap_or(element.state.text.current);
        for property in PaintProperty::ALL {
            if element.state.paint.spec(property).is_some() {
                continue;
            }
            let source = parent
                .filter(|_| element.dependencies.inherits(property))
                .map_or(&element.state.paint.target, |parent| &parent.paint);
            property.assign(&mut element.state.paint.current, source);
        }
        for property in [PaintProperty::BorderColor, PaintProperty::OutlineColor] {
            if element.state.paint.spec(property).is_none()
                && element.dependencies.uses_current_color(property)
            {
                let paint = &mut element.state.paint.current;
                match property {
                    PaintProperty::BorderColor if paint.border_width.is_some() => {
                        paint.border_color = Some(paint.color);
                    }
                    PaintProperty::OutlineColor if paint.outline_width.is_some() => {
                        paint.outline_color = Some(paint.color);
                    }
                    _ => {}
                }
            }
        }
        element.state.paint.sample_shadow();
        for property in TextProperty::ALL {
            if element.state.text.spec(property).is_some() {
                continue;
            }
            let source = parent
                .filter(|_| element.dependencies.inherits(property))
                .map_or(&element.state.text.target, |parent| &parent.text);
            element.state.text.current.inherit(property, source);
        }
        if element.state.text.spec(TextProperty::Size).is_none()
            && let Some(math) = element
                .relative
                .as_deref()
                .and_then(|relative| relative.text(TextProperty::Size))
            && (parent_display_font != parent_target_font
                || root_font_for_font_size != root_target_for_font_size)
        {
            element.state.text.current.size =
                Some(math.resolve_nonnegative(parent_display_font, root_font_for_font_size));
        }
        let own_display_font = element.state.text.current.size.unwrap_or(target_font);
        let root_display_font = parent.map_or(own_display_font, |parent| parent.root_font);
        let basis_changed =
            own_display_font != target_font || root_display_font != root_target_font;
        if basis_changed {
            for property in [
                TextProperty::LetterSpacing,
                TextProperty::WordSpacing,
                TextProperty::LineHeight,
                TextProperty::Indent,
            ] {
                if element.state.text.spec(property).is_some() {
                    continue;
                }
                let Some(math) = element
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.text(property))
                else {
                    continue;
                };
                let value = math.resolve_value(own_display_font, root_display_font);
                match property {
                    TextProperty::LetterSpacing => {
                        element.state.text.current.letter_spacing = Some(value);
                    }
                    TextProperty::WordSpacing => {
                        element.state.text.current.word_spacing = Some(value);
                    }
                    TextProperty::LineHeight => {
                        element.state.text.current.line_height = Some(LineHeight::Px(value));
                    }
                    TextProperty::Indent => {
                        element.state.text.current.indent = Some(value);
                    }
                    _ => {}
                }
            }
        }
        for property in LayoutProperty::ALL {
            if element.state.layout_anim.spec(property).is_some() {
                continue;
            }
            let source = parent
                .filter(|_| element.dependencies.inherits(property))
                .map_or(&element.state.layout_anim.target, |parent| &parent.layout);
            element.state.layout.dirty |=
                property.differs(&element.state.layout_anim.current, source);
            property.assign(&mut element.state.layout_anim.current, source);
        }
        let mut layout_changed = false;
        if basis_changed {
            if let Some(relative) = element.relative.as_deref() {
                if element
                    .state
                    .layout_anim
                    .spec(LayoutProperty::Padding)
                    .is_none()
                {
                    for side in BoxSide::ALL {
                        if let Some(math) = relative.padding(side) {
                            let length = math.resolve(own_display_font, root_display_font);
                            layout_changed |= set_inset_side(
                                &mut element.state.layout_anim.current.padding,
                                side,
                                length,
                            );
                        }
                    }
                }
                if element
                    .state
                    .layout_anim
                    .spec(LayoutProperty::Margin)
                    .is_none()
                {
                    for side in BoxSide::ALL {
                        if let Some(math) = relative.margin(side) {
                            let length = math.resolve(own_display_font, root_display_font);
                            layout_changed |= set_inset_side(
                                &mut element.state.layout_anim.current.margin,
                                side,
                                length,
                            );
                        }
                    }
                }
                for property in LayoutProperty::ALL {
                    if matches!(property, LayoutProperty::Padding | LayoutProperty::Margin) {
                        continue;
                    }
                    if element.state.layout_anim.spec(property).is_some() {
                        continue;
                    }
                    let Some(math) = relative.layout(property) else {
                        continue;
                    };
                    let layout = &mut element.state.layout_anim.current;
                    match property {
                        LayoutProperty::Width => {
                            layout_changed |= set_axis_length(
                                &mut layout.width,
                                math.resolve(own_display_font, root_display_font),
                            );
                        }
                        LayoutProperty::Height => {
                            layout_changed |= set_axis_length(
                                &mut layout.height,
                                math.resolve(own_display_font, root_display_font),
                            );
                        }
                        LayoutProperty::MinWidth => {
                            let length = math.resolve(own_display_font, root_display_font);
                            if layout.min_width != length {
                                layout.min_width = length;
                                layout_changed = true;
                            }
                        }
                        LayoutProperty::MinHeight => {
                            let length = math.resolve(own_display_font, root_display_font);
                            if layout.min_height != length {
                                layout.min_height = length;
                                layout_changed = true;
                            }
                        }
                        LayoutProperty::MaxWidth => {
                            let length = math.resolve(own_display_font, root_display_font);
                            if layout.max_width != length {
                                layout.max_width = length;
                                layout_changed = true;
                            }
                        }
                        LayoutProperty::MaxHeight => {
                            let length = math.resolve(own_display_font, root_display_font);
                            if layout.max_height != length {
                                layout.max_height = length;
                                layout_changed = true;
                            }
                        }
                        LayoutProperty::FlexBasis => {
                            let length = math.resolve(own_display_font, root_display_font);
                            if layout.flex_basis.as_ref() != Some(&length) {
                                layout.flex_basis = Some(length);
                                layout_changed = true;
                            }
                        }
                        LayoutProperty::BorderWidth => {
                            if element.state.paint.target.border_width.is_none() {
                                continue;
                            }
                            let width = math.resolve_value(own_display_font, root_display_font);
                            let border = crate::foundation::geom::Insets::all(width);
                            if layout.border != border {
                                layout.border = border;
                                layout_changed = true;
                            }
                            if element.state.paint.current.border_width.is_some() {
                                element.state.paint.current.border_width = Some(width);
                            }
                        }
                        LayoutProperty::Top => {
                            layout_changed |= set_inset_side(
                                &mut layout.inset,
                                BoxSide::Top,
                                math.resolve(own_display_font, root_display_font),
                            );
                        }
                        LayoutProperty::Right => {
                            layout_changed |= set_inset_side(
                                &mut layout.inset,
                                BoxSide::Right,
                                math.resolve(own_display_font, root_display_font),
                            );
                        }
                        LayoutProperty::Bottom => {
                            layout_changed |= set_inset_side(
                                &mut layout.inset,
                                BoxSide::Bottom,
                                math.resolve(own_display_font, root_display_font),
                            );
                        }
                        LayoutProperty::Left => {
                            layout_changed |= set_inset_side(
                                &mut layout.inset,
                                BoxSide::Left,
                                math.resolve(own_display_font, root_display_font),
                            );
                        }
                        LayoutProperty::RowGap => {
                            let gap = math.resolve_value(own_display_font, root_display_font);
                            if layout.row_gap != gap {
                                layout.row_gap = gap;
                                layout_changed = true;
                            }
                        }
                        LayoutProperty::ColumnGap => {
                            let gap = math.resolve_value(own_display_font, root_display_font);
                            if layout.column_gap != gap {
                                layout.column_gap = gap;
                                layout_changed = true;
                            }
                        }
                        LayoutProperty::FlexGrow | LayoutProperty::FlexShrink => {}
                        LayoutProperty::Padding | LayoutProperty::Margin => unreachable!(),
                    }
                }
            }
        }
        if basis_changed {
            if element.state.paint.spec(PaintProperty::Transform).is_none()
                && let Some(relative) = element
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.transform())
            {
                let transform = relative.resolve(own_display_font, root_display_font);
                if element.state.paint.current.transform != transform {
                    element.state.paint.current.transform = transform;
                }
            }
            if element
                .state
                .paint
                .spec(PaintProperty::TransformOrigin)
                .is_none()
                && let Some(relative) = element
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.transform_origin())
            {
                let origin = relative.resolve(own_display_font, root_display_font);
                if element.state.paint.current.transform_origin != origin {
                    element.state.paint.current.transform_origin = origin;
                }
            }
            if element
                .state
                .paint
                .spec(PaintProperty::OutlineWidth)
                .is_none()
                && let Some(math) = element
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.paint(PaintProperty::OutlineWidth))
            {
                let width = math.resolve_nonnegative(own_display_font, root_display_font);
                if element.state.paint.current.outline_width != Some(width) {
                    element.state.paint.current.outline_width = Some(width);
                }
            }
            if element
                .state
                .paint
                .spec(PaintProperty::OutlineOffset)
                .is_none()
                && let Some(math) = element
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.paint(PaintProperty::OutlineOffset))
            {
                let offset = math.resolve_value(own_display_font, root_display_font);
                if element.state.paint.current.outline_offset != Some(offset) {
                    element.state.paint.current.outline_offset = Some(offset);
                }
            }
            if element.state.paint.spec(PaintProperty::Radius).is_none()
                && let Some(relative) = element
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.radius())
            {
                let radius = relative.resolve(
                    own_display_font,
                    root_display_font,
                    element.state.paint.target.radius,
                );
                if element.state.paint.current.radius != radius {
                    element.state.paint.current.radius = radius;
                }
            }
            if element.state.paint.spec(PaintProperty::Shadow).is_none()
                && let Some(relative) = element
                    .relative
                    .as_deref()
                    .and_then(|relative| relative.shadows())
            {
                let shadows = relative.resolve(
                    own_display_font,
                    root_display_font,
                    &element.state.paint.target.shadows,
                );
                if element.state.paint.current.shadows != shadows {
                    element.state.paint.current.shadows = shadows;
                }
            }
        }
        if layout_changed {
            element.state.layout.dirty = true;
        }
        let text_changed = before_text != element.state.text.current;
        let metrics_changed = (text_changed || !element.content_parts.is_empty())
            && element.apply_text_metrics(root_display_font).needs_layout();
        let propagation = element.decoration_propagation.as_ref();
        let inherited = parent
            .filter(|_| !node.formatting.atomic_inline)
            .filter(|_| propagation.is_none_or(|propagation| propagation.inherit_parent))
            .map_or(&[][..], |parent| parent.decorations.as_ref());
        let own = propagation
            .and_then(|propagation| propagation.own.as_ref())
            .map(|target| {
                let mut value = target.clone();
                if let Some(size) = element.state.text.current.size {
                    value.font.size = size;
                }
                if let Some(weight) = element.state.text.current.weight {
                    value.font.weight = weight;
                }
                value.color = element.state.paint.current.color;
                crate::style::DecorationBinding {
                    origin: crate::style::DecorationOrigin::Live(id),
                    value,
                }
            });
        element.state.decorations.resolve(inherited, own);
        element.state.paint.resolve_shadow_color();
        let current =
            crate::style::DisplayStyle::of(&element.state, root_display_font, root_target_font);
        let children = node.children.clone();
        if metrics_changed || layout_changed {
            self.invalidate_layout_node(id);
        }
        for child in children {
            self.resolve_display_style_from(child, Some(&current), previous_text);
        }
    }

    /// Fold the translate each node still owes over the declared offset layout already applied.
    ///
    /// Paint and hit testing add `owed` through [`crate::tree::state::OffsetState::total`], so a
    /// subtree moves with its root and the declared half is never counted twice.
    fn fold_paint_shift(&mut self) {
        let mut roots: SmallVec<[NodeId; 8]> = SmallVec::new();
        roots.extend(self.root);
        roots.extend(self.held.iter().copied());
        for root in roots {
            self.fold_paint_shift_from(root, Point::ZERO);
        }
    }

    fn fold_paint_shift_from(&mut self, id: NodeId, inherited: Point) {
        let inherited = if self.is_promoted(id) {
            Point::ZERO
        } else {
            inherited
        };
        let Some(node) = self.arena.get(id) else {
            return;
        };
        let owed = Point::new(
            inherited.x + node.element.state.paint.current.translate.x
                - node.element.state.paint.target.translate.x,
            inherited.y + node.element.state.paint.current.translate.y
                - node.element.state.paint.target.translate.y,
        );
        let children = node.children.clone();
        if let Some(node) = self.arena.get_mut(id) {
            node.element.state.offsets.owed = owed;
        }
        for child in children {
            self.fold_paint_shift_from(child, owed);
        }
    }

    /// Rebuild only the scopes the queue names, when each one can answer its own view.
    ///
    /// A queue that cannot be served leaves the full build to the caller; the held
    /// versions still drive the ordinary reuse check there.
    pub fn rebuild_pending_scopes(&mut self, cx: &mut Cx<'_>) -> BuildOutcome {
        self.prepare_build(cx);
        // The routing queue needs no store: a routed read names its scope without a
        // cell write, so a lane with no signals still serves what it queued.
        let mut dirty = std::mem::take(&mut self.pending_build_scopes);
        let pending = self.take_signal_build();
        dirty.extend(pending.pending_build_scopes);
        let dirty_count = dirty.len();
        let full_requested = pending.full_build;
        self.force_full_build |= full_requested;
        if full_requested
            || dirty.contains(&crate::tree::template::ROOT_SCOPE)
            || cx.snapshot_moved(&self.root_reads)
        {
            if std::env::var_os("UI_FRAME_TRACE").is_some() {
                eprintln!(
                    "[phase] rebuild_outcome=full dirty={} full_requested={} root_changed={}",
                    dirty_count,
                    full_requested,
                    cx.snapshot_moved(&self.root_reads)
                );
            }
            if full_requested {
                dirty.insert(crate::tree::template::ROOT_SCOPE);
            }
            self.pending_build_scopes = dirty;
            return BuildOutcome::NeedsFullBuild;
        }
        if dirty.is_empty() {
            if std::env::var_os("UI_FRAME_TRACE").is_some() {
                eprintln!("[phase] rebuild_outcome=none dirty=0");
            }
            cx.finish_signals_build();
            return BuildOutcome::NoBuildNeeded;
        }
        if self.root.is_none() {
            self.pending_build_scopes = dirty;
            return BuildOutcome::NeedsFullBuild;
        }
        let Some(targets) = self.minimal_dirty_targets(&dirty) else {
            self.pending_build_scopes = dirty;
            return BuildOutcome::NeedsFullBuild;
        };
        if targets.is_empty() {
            if std::env::var_os("UI_FRAME_TRACE").is_some() {
                eprintln!("[phase] rebuild_outcome=covered dirty={dirty_count}");
            }
            cx.finish_signals_build();
            return BuildOutcome::NoBuildNeeded;
        }
        if std::env::var_os("UI_FRAME_TRACE").is_some() {
            eprintln!(
                "[phase] rebuild_outcome=partial dirty={} targets={}",
                dirty_count,
                targets.len()
            );
        }
        cx.install_reuse(self.reuse_map());
        cx.install_pending_build_scopes(dirty.clone());
        let _observation = cx.take_signal_observation();
        let checkpoint = cx.checkpoint_build();
        let mut tree = std::mem::take(&mut self.tree);
        let Some(staged) = self.stage_dirty_outputs(targets, &mut tree, cx) else {
            tree.reset();
            self.tree = tree;
            cx.rollback_build(checkpoint);
            self.pending_build_scopes = dirty;
            return BuildOutcome::NeedsFullBuild;
        };
        let mut stats = RenderStats::default();
        for output in staged {
            let scope = output.scope;
            let path = scope.path;
            let region = output.region;
            tree = output.tree;
            if let Some((parent, position)) = self.region_placement(scope.output) {
                let old = self.regions.elements(scope.output);
                let specs = tree.regions.elements(region);
                if let (Some(root), [previous]) = (tree.regions.root(region), old.as_slice()) {
                    if let Some(previous) = self.arena.get(*previous) {
                        tree.stamp_placement(root, previous.placement);
                    }
                }
                let mut siblings = self
                    .arena
                    .get(parent)
                    .map(|node| node.children.to_vec())
                    .unwrap_or_default();
                let (updated, changed) = self
                    .reconcile_output(parent, &old, &mut tree, &specs, position, cx, &mut stats);
                let end = position.saturating_add(old.len()).min(siblings.len());
                siblings.splice(position..end, updated);
                self.arena
                    .set_children(parent, siblings.into_iter().collect());
                self.sync_paint_children(parent);
                if changed {
                    self.invalidate_layout_node(parent);
                }
                self.commit_scopes(&mut tree, Some(path));
                self.materialize_paragraph(parent);
                continue;
            }
            let Some(spec) = tree.regions.root(region) else {
                log::error!("window output requires one explicit element root");
                self.tree = tree;
                cx.clear_reuse();
                self.pending_build_scopes = dirty;
                return BuildOutcome::NeedsFullBuild;
            };
            let Some(previous_output) = self.regions.single(scope.output) else {
                log::error!("live window region has no element root");
                continue;
            };
            let Some(previous) = self.arena.get(previous_output) else {
                continue;
            };
            let parent = previous.parent;
            let placement = previous.placement;
            let position = parent
                .and_then(|parent| self.arena.get(parent))
                .and_then(|parent| {
                    parent
                        .children
                        .iter()
                        .position(|child| *child == previous_output)
                });
            let identity = Identity::of_tree(&tree, spec);
            let route = match parent.and_then(|parent| self.arena.get(parent)) {
                Some(parent) => child_route(parent.route, identity, position.unwrap_or(0) as u32),
                None => root_route(identity),
            };
            tree.stamp_placement(spec, placement);
            let (updated, changed) =
                self.update_element(previous_output, route, spec, &mut tree, cx, &mut stats);
            if updated != previous_output {
                if let Some(parent) = parent {
                    if let Some(node) = self.arena.get_mut(parent) {
                        node.children
                            .insert(position.unwrap_or(node.children.len()), updated);
                    }
                    self.sync_paint_children(parent);
                } else {
                    self.root = Some(updated);
                }
                for projection in &mut self.projections {
                    if projection.parent == previous_output {
                        projection.parent = updated;
                    }
                    for output in &mut projection.outputs {
                        if *output == previous_output {
                            *output = updated;
                        }
                    }
                }
            }
            if changed {
                if let Some(parent) = parent {
                    self.invalidate_layout_node(parent);
                }
            }
            self.commit_scopes(&mut tree, Some(path));
        }
        cx.clear_reuse();
        cx.commit_build(checkpoint);
        self.commit_popups();
        for (path, instance) in std::mem::take(&mut self.mounted) {
            if let Some(hooks) = instance.hooks() {
                cx.with_mounted_scope(path, |cx| hooks.on_mount(cx));
            }
        }
        self.style_pass(cx.style_resolver(), cx);
        self.sync_style_paint();
        self.subscribe_signals();
        tree.reset();
        self.tree = tree;
        cx.finish_signals_build();
        self.retain_resources(cx, false);
        BuildOutcome::Rebuilt
    }

    #[doc(hidden)]
    pub fn has_lazy_viewports(&self) -> bool {
        !self.lazy_receivers.is_empty()
    }

    fn lazy_receiver(&self, boundary: Id) -> Option<Id> {
        self.lazy_receivers.get(&boundary).copied().flatten()
    }

    /// Pin mounted interaction owners by generation until the next routing settlement.
    #[doc(hidden)]
    pub fn set_virtual_pins(&mut self, pins: impl IntoIterator<Item = NodeId>) {
        self.virtual_pins = pins
            .into_iter()
            .filter(|node| self.node(*node).is_some())
            .collect();
    }

    /// Feed natural slot measurements into immutable geometry and return anchor shifts.
    #[doc(hidden)]
    pub fn measure_virtual_viewports(
        &mut self,
        scale: f32,
        logical_offsets: &[(NodeId, Point)],
    ) -> Vec<(NodeId, Point)> {
        let mut revisions = Vec::new();
        let mut failures = Vec::new();
        for scope in self.scopes.values() {
            let Some(lazy) = &scope.lazy else { continue };
            let Some(root) = self.regions.root(scope.output) else {
                continue;
            };
            if self.within_held(root) {
                continue;
            }
            let logical = logical_offsets
                .iter()
                .find(|(node, _)| *node == root)
                .map_or(Point::ZERO, |(_, offset)| *offset);
            let Some(snapshot) = lazy.current_snapshot(root, &self.arena, scale, logical) else {
                continue;
            };
            if let Some(previous) = &lazy.pending_anchor {
                let delta = lazy.effective().anchor_shift(previous, snapshot);
                if !delta.x.is_finite() || !delta.y.is_finite() {
                    failures.push((scope.path, crate::ViewportBuildError::InvalidSlotGeometry));
                } else {
                    revisions.push((scope.path, lazy.measured.clone(), root, delta));
                }
                continue;
            }
            let anchor_shift = |revision: &crate::view::lazy::LazyDeclaration| {
                revision.anchor_shift(&lazy.content, snapshot)
            };
            if lazy.measured.is_some()
                && (lazy.measurements_invalid
                    || lazy.content.snapshot.is_some_and(|previous| {
                        previous.size.w != snapshot.size.w || previous.scale != scale
                    }))
            {
                let delta = anchor_shift(&lazy.declaration);
                if !delta.x.is_finite() || !delta.y.is_finite() {
                    failures.push((scope.path, crate::ViewportBuildError::InvalidSlotGeometry));
                } else {
                    revisions.push((scope.path, None, root, delta));
                }
                continue;
            }
            if !lazy.effective().natural_height()
                || lazy.content.failure.is_some()
                || lazy.pending_failure.is_some()
            {
                continue;
            }
            let Some(_) = &lazy.content.plan else {
                continue;
            };
            if !lazy
                .content
                .recipe
                .as_ref()
                .is_some_and(|recipe| recipe.same(lazy.effective()))
            {
                continue;
            }
            let hosts: Vec<_> = crate::layout::engine::LayoutStore::layout_children(self, root)
                .into_iter()
                .filter(|node| {
                    matches!(
                        self.node(*node)
                            .and_then(|node| node.element.virtual_layout),
                        Some(crate::view::lazy::VirtualLayout::Extent(_))
                    )
                })
                .collect();
            let sizes: Vec<_> = hosts
                .into_iter()
                .flat_map(|host| crate::layout::engine::LayoutStore::layout_children(self, host))
                .filter_map(|slot| {
                    let node = self.node(slot)?;
                    if self.within_held(slot) || node.element.state.layout.dirty {
                        return None;
                    }
                    let Some(crate::view::lazy::VirtualLayout::MeasuredSlot(identity, _)) =
                        node.element.virtual_layout
                    else {
                        return None;
                    };
                    Some((identity, node.element.state.layout.border_box.size))
                })
                .collect();
            let revision = match lazy.effective().measured(&sizes, snapshot.size) {
                Ok(Some(revision)) => revision,
                Ok(None) => continue,
                Err(error) => {
                    log::error!("virtual measurement rejected: {error}");
                    failures.push((scope.path, error));
                    continue;
                }
            };
            if revision.same(lazy.effective()) {
                continue;
            }
            let delta = anchor_shift(&revision);
            if !delta.x.is_finite() || !delta.y.is_finite() {
                failures.push((scope.path, crate::ViewportBuildError::InvalidSlotGeometry));
                continue;
            }
            revisions.push((scope.path, Some(revision), root, delta));
        }
        for (scope, error) in failures {
            if let Some(lazy) = self
                .scopes
                .get_mut(&scope)
                .and_then(|scope| scope.lazy.as_mut())
            {
                lazy.pending_failure = Some(error);
                lazy.pending_anchor = None;
            }
        }
        let mut shifts = Vec::new();
        for (scope, revision, root, delta) in revisions {
            if let Some(lazy) = self
                .scopes
                .get_mut(&scope)
                .and_then(|scope| scope.lazy.as_mut())
            {
                lazy.measured = revision;
                if lazy.pending_anchor.is_none() {
                    lazy.measurements_invalid = false;
                }
                lazy.pending_anchor = None;
                shifts.push((root, delta));
            }
        }
        shifts
    }

    fn virtual_interaction_owners(&self) -> Vec<NodeId> {
        let mut pins = self.virtual_pins.clone();
        pins.extend(self.nodes().filter_map(|node| {
            let reference = node
                .element
                .interaction
                .semantics
                .active_descendant
                .as_ref()?;
            let target = self.capture_target(reference).ok()?;
            self.resolve_target(&target).ok()
        }));
        pins.extend(self.popups.values().filter_map(|popup| {
            popup
                .captured
                .as_ref()
                .and_then(|target| self.resolve_target(target).ok())
        }));
        pins
    }

    fn viewport_pins(&self, root: NodeId, plans: &FastMap<NodeId, Vec<Id>>) -> Vec<Id> {
        plans.get(&root).cloned().unwrap_or_default()
    }

    fn lazy_boundary_by_root(&self, root: NodeId) -> Option<Id> {
        self.lazy_boundaries.get(&root).copied()
    }

    fn virtual_owner_identities<F>(
        &self,
        owners: Vec<NodeId>,
        accepts: F,
    ) -> FastMap<NodeId, Vec<Id>>
    where
        F: Fn(NodeId, Id) -> bool,
    {
        let mut by_root: FastMap<NodeId, Vec<Id>> = FastMap::default();
        for owner in owners {
            let mut current = owner;
            let mut identity = None;
            while let Some(node) = self.node(current) {
                if matches!(
                    node.element.virtual_layout,
                    Some(
                        crate::view::lazy::VirtualLayout::Slot(..)
                            | crate::view::lazy::VirtualLayout::MeasuredSlot(..)
                    )
                ) {
                    identity = match node.element.virtual_layout {
                        Some(
                            crate::view::lazy::VirtualLayout::Slot(key, _)
                            | crate::view::lazy::VirtualLayout::MeasuredSlot(key, _),
                        ) => Some(key),
                        _ => None,
                    };
                }
                if matches!(
                    node.element.virtual_layout,
                    Some(crate::view::lazy::VirtualLayout::Extent(_))
                ) && let Some(boundary_root) = node.parent
                    && let Some(identity) = identity
                    && accepts(boundary_root, identity)
                {
                    let pinned = by_root.entry(boundary_root).or_default();
                    if !pinned.contains(&identity) {
                        pinned.push(identity);
                    }
                }
                let Some(parent) = node.parent else { break };
                current = parent;
            }
        }
        by_root
    }

    #[doc(hidden)]
    pub fn viewports_ready_for_paint(
        &self,
        scale: f32,
        logical_offsets: &[(NodeId, Point)],
    ) -> bool {
        if !self.has_lazy_viewports() {
            return true;
        }
        let owners = self.virtual_interaction_owners();
        let owners = self.virtual_owner_identities(owners, |boundary, identity| {
            self.lazy_boundary_by_root(boundary)
                .and_then(|path| self.lazy_receiver(path))
                .is_some_and(|path| {
                    self.scopes
                        .get(&path)
                        .and_then(|scope| scope.lazy.as_ref())
                        .and_then(|lazy| lazy.content.plan.as_ref())
                        .is_some_and(|plan| plan.slots.iter().any(|slot| slot.identity == identity))
                })
        });
        let dirty_nodes = self.pending_virtual_layout_nodes();
        self.lazy_boundaries.iter().all(|(root, path)| {
            let Some(scope) = self.scopes.get(path) else {
                return false;
            };
            let Some(lazy) = &scope.lazy else {
                return false;
            };
            let Some(content_path) = self.lazy_receiver(scope.path) else {
                return false;
            };
            let Some(content) = self.scopes.get(&content_path) else {
                return false;
            };
            if self.regions.root(scope.output) != Some(*root) {
                return false;
            }
            if self.within_held(*root)
                || lazy.extent_state(*root, &self.arena)
                    == crate::view::ViewportExtentState::Suspended
            {
                return true;
            }
            if self.region_placement(content.output).is_none() {
                return false;
            }
            let logical_offset = logical_offsets
                .iter()
                .find(|(id, _)| *id == *root)
                .map_or(Point::ZERO, |(_, offset)| *offset);
            let pins = self.viewport_pins(*root, &owners);
            lazy.content.snapshot.is_some()
                && (!lazy.declaration.independent_extent()
                    || dirty_nodes
                        .iter()
                        .all(|id| !self.element_within(*id, *root)))
                && lazy
                    .pending_pinned_snapshot(*root, &self.arena, scale, logical_offset, &pins)
                    .is_none()
                && matches!(
                    lazy.extent_state(*root, &self.arena),
                    crate::view::ViewportExtentState::Valid
                        | crate::view::ViewportExtentState::Failed(_)
                )
        })
    }

    #[doc(hidden)]
    pub fn viewport_extent_state(&self, root: NodeId) -> Option<crate::view::ViewportExtentState> {
        self.scopes.values().find_map(|scope| {
            let boundary = scope.lazy.as_ref()?;
            (self.regions.root(scope.output) == Some(root))
                .then(|| boundary.extent_state(root, &self.arena))
        })
    }

    /// Realize finite lazy receiving regions against this solve's content geometry.
    #[doc(hidden)]
    pub fn realize_viewports(
        &mut self,
        cx: &mut Cx<'_>,
        scale: f32,
        logical_offsets: &[(NodeId, Point)],
    ) -> Result<bool, crate::view::ViewportBuildError> {
        self.realize_viewports_with_failure(cx, scale, logical_offsets, None)
    }

    /// Fail pending regions without running their recipes when the update budget is exhausted.
    #[doc(hidden)]
    pub fn fail_pending_viewports(
        &mut self,
        cx: &mut Cx<'_>,
        scale: f32,
        logical_offsets: &[(NodeId, Point)],
        failure: crate::view::ViewportBuildError,
    ) -> Result<bool, crate::view::ViewportBuildError> {
        self.realize_viewports_with_failure(cx, scale, logical_offsets, Some(failure))
    }

    fn realize_viewports_with_failure(
        &mut self,
        cx: &mut Cx<'_>,
        scale: f32,
        logical_offsets: &[(NodeId, Point)],
        forced_failure: Option<crate::view::ViewportBuildError>,
    ) -> Result<bool, crate::view::ViewportBuildError> {
        use crate::view::{LazyContent, ViewportBuildError};
        if !self.has_lazy_viewports() {
            return Ok(false);
        }
        let owners = self.virtual_interaction_owners();
        let owners = self.virtual_owner_identities(owners, |boundary, identity| {
            let Some(lazy) = self
                .lazy_boundary_by_root(boundary)
                .and_then(|path| self.scopes.get(&path))
                .and_then(|scope| scope.lazy.as_ref())
            else {
                return false;
            };
            lazy.content
                .plan
                .as_ref()
                .is_some_and(|plan| plan.slots.iter().any(|slot| slot.identity == identity))
        });
        let mut targets = Vec::new();
        for boundary in self.scopes.values().filter(|scope| scope.lazy.is_some()) {
            let Some(lazy) = &boundary.lazy else { continue };
            let content_path = self
                .lazy_receiver(boundary.path)
                .ok_or(ViewportBuildError::ContentUnavailable)?;
            let content_scope = self
                .scopes
                .get(&content_path)
                .ok_or(ViewportBuildError::ContentUnavailable)?;
            let root = self
                .regions
                .root(boundary.output)
                .ok_or(ViewportBuildError::ContentUnavailable)?;
            if self.within_held(root)
                || lazy.extent_state(root, &self.arena)
                    == crate::view::ViewportExtentState::Suspended
            {
                continue;
            }
            if self.arena.get(root).is_none()
                || self.region_placement(content_scope.output).is_none()
            {
                return Err(ViewportBuildError::ContentUnavailable);
            }
            let logical_offset = logical_offsets
                .iter()
                .find(|(id, _)| *id == root)
                .map_or(Point::ZERO, |(_, offset)| *offset);
            let pins = self.viewport_pins(root, &owners);
            let Some(snapshot) =
                lazy.pending_pinned_snapshot(root, &self.arena, scale, logical_offset, &pins)
            else {
                continue;
            };
            targets.push((
                boundary.path,
                root,
                boundary.output,
                content_scope.clone(),
                lazy.effective().clone(),
                snapshot,
                lazy.content.clone(),
                pins,
                lazy.pending_failure,
            ));
        }
        if targets.is_empty() {
            return Ok(false);
        }
        let paths: crate::foundation::collections::FastSet<Id> =
            targets.iter().map(|(path, ..)| *path).collect();
        targets.retain(|(path, ..)| {
            let mut parent = self.scopes.get(path).map(|scope| scope.parent);
            while let Some(scope) = parent.and_then(|parent| self.scopes.get(&parent)) {
                if paths.contains(&scope.path) {
                    return false;
                }
                parent = Some(scope.parent);
            }
            true
        });
        self.prepare_build(cx);
        cx.install_reuse(self.reuse_map());
        let checkpoint = cx.checkpoint_build();
        let mut staged = Vec::new();
        for (boundary, root, output, scope, declaration, snapshot, previous, pins, failure) in
            targets
        {
            let result = match failure.or(forced_failure) {
                Some(error) => Err(error),
                None => {
                    let _events = crate::view::EventBuildGuard::enter();
                    declaration.build(&snapshot, &previous, &pins)
                }
            };
            let (plan, failure) = match result {
                Ok(plan) => (Some(Rc::new(plan)), None),
                Err(error) => {
                    log::error!("lazy viewport plan rejected: {error}");
                    (None, Some(error))
                }
            };
            let mut content = LazyContent {
                plan,
                snapshot: Some(snapshot),
                recipe: Some(declaration),
                failure,
            };
            let mut tree = ElementTree::new();
            let local_checkpoint = cx.checkpoint_build();
            let mut region = BuildSession::new(cx, &mut tree).rebuild(
                content.view(),
                &scope,
                &self.scopes,
                &self.task_mounts,
                &self.regions,
            );
            if tree.invalid_output {
                cx.rollback_build_region(local_checkpoint);
                cx.install_reuse(self.reuse_map());
                log::error!("lazy viewport content requires compatible element receivers");
                content.plan = None;
                content.failure = Some(ViewportBuildError::ContentUnavailable);
                region = BuildSession::new(cx, &mut tree).rebuild(
                    content.view(),
                    &scope,
                    &self.scopes,
                    &self.task_mounts,
                    &self.regions,
                );
            }
            if tree.invalid_output || self.region_placement(scope.output).is_none() {
                cx.rollback_build(checkpoint);
                cx.clear_reuse();
                return Err(ViewportBuildError::ContentUnavailable);
            }
            staged.push((boundary, root, output, scope, content, region, tree));
        }
        if staged.iter().any(|(boundary, root, output, scope, ..)| {
            self.scopes
                .get(boundary)
                .is_none_or(|scope| scope.output != *output)
                || self.regions.root(*output) != Some(*root)
                || self.region_placement(scope.output).is_none()
        }) {
            cx.rollback_build(checkpoint);
            cx.clear_reuse();
            return Err(ViewportBuildError::ContentUnavailable);
        }
        for (boundary, _, _, scope, content, region, mut tree) in staged {
            // Sibling replacements can move the region, so resolve its position at commit.
            let Some((parent, position)) = self.region_placement(scope.output) else {
                log::error!("validated lazy content region lost its placement during commit");
                continue;
            };
            let old = self.regions.elements(scope.output);
            let specs = tree.regions.elements(region);
            let mut siblings = self
                .arena
                .get(parent)
                .map(|node| node.children.to_vec())
                .unwrap_or_default();
            let (updated, changed) = self.reconcile_output(
                parent,
                &old,
                &mut tree,
                &specs,
                position,
                cx,
                &mut RenderStats::default(),
            );
            let end = position.saturating_add(old.len()).min(siblings.len());
            siblings.splice(position..end, updated);
            self.arena
                .set_children(parent, siblings.into_iter().collect());
            self.sync_paint_children(parent);
            if changed {
                self.invalidate_layout_node(parent);
            }
            self.commit_scopes(&mut tree, Some(scope.path));
            if let Some(boundary) = self
                .scopes
                .get_mut(&boundary)
                .and_then(|scope| scope.lazy.as_mut())
            {
                boundary.content = content;
                boundary.pending_failure = None;
            }
        }
        cx.clear_reuse();
        cx.commit_build(checkpoint);
        self.commit_popups();
        for (path, instance) in std::mem::take(&mut self.mounted) {
            if let Some(hooks) = instance.hooks() {
                cx.with_mounted_scope(path, |cx| hooks.on_mount(cx));
            }
        }
        self.style_pass(cx.style_resolver(), cx);
        self.sync_style_paint();
        self.subscribe_signals();
        self.retain_resources(cx, false);
        Ok(true)
    }

    fn stage_dirty_outputs(
        &self,
        targets: Vec<Id>,
        tree: &mut ElementTree,
        cx: &mut Cx<'_>,
    ) -> Option<Vec<StagedOutput>> {
        let mut staged = Vec::with_capacity(targets.len());
        for path in targets {
            let scope = self.scopes.get(&path)?.clone();
            let view = scope.instance.as_ref().and_then(NodeInstance::rebuild)?;
            let region = BuildSession::new(cx, tree).rebuild(
                view,
                &scope,
                &self.scopes,
                &self.task_mounts,
                &self.regions,
            );
            if tree.invalid_output {
                log::error!(
                    "output attributes or content require a compatible explicit element root"
                );
                return None;
            }
            if let Some((parent, _)) = self.region_placement(scope.output) {
                if !tree.regions.spans(region).is_empty()
                    && self
                        .receivers
                        .get(&parent)
                        .is_none_or(|receiver| receiver.paragraph.is_none())
                {
                    log::error!("inline output requires an explicit Text receiver");
                    return None;
                }
            } else if tree.regions.root(region).is_none()
                || self.regions.root(scope.output).is_none()
            {
                log::error!("window output requires one explicit element root");
                return None;
            }
            staged.push(StagedOutput {
                scope,
                region,
                tree: std::mem::take(tree),
            });
        }
        Some(staged)
    }

    fn retain_resources(&mut self, cx: &Cx<'_>, full: bool) {
        let mut live: crate::foundation::collections::FastSet<Id> =
            self.scopes.keys().copied().collect();
        live.insert(crate::tree::template::ROOT_SCOPE);
        let resources = std::rc::Rc::make_mut(&mut self.resources);
        cx.retain_resources(&live, full, &mut resources.images, &mut resources.canvases);
    }

    /// Queue the retained scopes whose own reads this frame answers differently.
    ///
    /// A component that asked about hover, focus or a drag owns that answer the way it owns
    /// a signal read, but the router changes it without a write that could name the scope.
    /// Comparing the recorded answers with the frame's snapshot finds those scopes, so a
    /// pointer move re-declares only the components that asked about it. The merged
    /// subtree readings stay out: an enclosing component that never asked is not rebuilt
    /// because something below it did.
    pub fn invalidate_changed_dependencies(&mut self, cx: &mut Cx<'_>) {
        let mut stale = SmallVec::<[Id; 4]>::new();
        for scope in self.scopes.values() {
            if cx.snapshot_moved(&scope.own_deps) {
                stale.push(scope.path);
            }
        }
        self.pending_build_scopes.extend(stale);
    }

    /// Run the style pass alone after a provider write or a routing change.
    ///
    /// A provider cell is read after the build and a routed answer reaches the style record
    /// as state, so neither has to declare: the pass re-resolves the records whose inputs
    /// moved, and no component runs.
    pub fn restyle(&mut self, cx: &mut Cx<'_>) -> bool {
        self.prepare_build(cx);
        let _observation = cx.take_signal_observation();
        if self.root.is_none() {
            return false;
        }
        self.style_pass(cx.style_resolver(), cx);
        self.sync_style_paint();
        self.retain_resources(cx, false);
        cx.finish_signals_build();
        true
    }

    /// The scopes a dirty queue asks to re-declare. `None` asks for the full render
    /// instead, when a dirty scope cannot answer its own view.
    fn minimal_dirty_targets(
        &self,
        dirty: &crate::foundation::collections::FastSet<Id>,
    ) -> Option<Vec<Id>> {
        // Classify first: only a scope that can re-declare itself may be rebuilt, and
        // an ancestor's rebuild already re-declares the scope below it.
        let mut rebuild_paths: crate::foundation::collections::FastSet<Id> =
            crate::foundation::collections::FastSet::default();
        for path in dirty {
            let scope = self.scopes.get(path)?;
            let mut ancestor = scope.parent;
            while let Some(outer) = self.scopes.get(&ancestor) {
                if self.regions.root(scope.output).is_none()
                    || self.regions.root(outer.output) != self.regions.root(scope.output)
                {
                    break;
                }
                if !outer.permits_inner_rebuild {
                    return None;
                }
                ancestor = outer.parent;
            }
            if scope
                .instance
                .as_ref()
                .is_some_and(NodeInstance::can_rebuild)
            {
                rebuild_paths.insert(*path);
            } else {
                return None;
            }
        }
        let mut targets = Vec::new();
        for path in &rebuild_paths {
            let mut ancestor = self.scopes.get(path)?.parent;
            let mut covered = false;
            while let Some(hop) = self.scopes.get(&ancestor) {
                if rebuild_paths.contains(&hop.path) {
                    covered = true;
                    break;
                }
                ancestor = hop.parent;
            }
            if !covered {
                targets.push(*path);
            }
        }
        Some(targets)
    }

    fn reuse_map(&self) -> FastMap<Id, Reuse> {
        self.scopes
            .values()
            .filter_map(|scope| {
                let outputs = self.regions.elements(scope.output);
                let elements: Option<Vec<_>> = outputs
                    .iter()
                    .map(|output| {
                        let node = self.arena.get(*output)?;
                        Some(crate::cx::ReusedElement {
                            output: *output,
                            template: node.template,
                            key: node.key,
                            owner: node.owner,
                            placement: node.placement,
                        })
                    })
                    .collect();
                Some((
                    scope.path,
                    Reuse {
                        parent: scope.parent,
                        popup: scope.popup.as_ref().map(|popup| popup.anchor.clone()),
                        lazy: scope.lazy.clone(),
                        region: scope.output,
                        elements: elements?,
                        spans: self.regions.spans(scope.output),
                        props: scope.props,
                        deps: scope.deps.clone(),
                        instance: scope.instance.clone(),
                        env: scope.env.clone(),
                        provided: scope.provided.clone(),
                        output: self.regions.root(scope.output),
                        overlay: scope.overlay.clone(),
                    },
                ))
            })
            .collect()
    }

    fn scope_within(&self, mut path: Id, ancestor: Id) -> bool {
        loop {
            if path == ancestor {
                return true;
            }
            let Some(scope) = self.scopes.get(&path) else {
                return false;
            };
            path = scope.parent;
        }
    }

    fn region_placement(&self, target: RegionId) -> Option<(NodeId, usize)> {
        if let Some(found) = self.region_placements.get(&target).copied()
            && self.arena.get(found.0).is_some()
            && !self.within_held(found.0)
            && self.receivers.contains_key(&found.0)
            && self.regions.items(target).is_some()
        {
            return Some(found);
        }
        #[cfg(test)]
        self.region_placement_fallbacks
            .set(self.region_placement_fallbacks.get() + 1);
        for (parent, children) in &self.receivers {
            if self.within_held(*parent) || self.arena.get(*parent).is_none() {
                continue;
            }
            let mut position = 0;
            for item in &children.items {
                if let OutputItem::Region(region) = item {
                    if let Some(offset) = self.regions.offset(*region, target) {
                        return Some((*parent, position + offset));
                    }
                    position += self.regions.elements(*region).len();
                }
            }
        }
        None
    }

    fn materialize_paragraph(&mut self, parent: NodeId) {
        let Some(receiver) = self.receivers.get(&parent) else {
            return;
        };
        let Some(paragraph) = &receiver.paragraph else {
            return;
        };
        let spans = self.regions.spans_in(&receiver.items);
        let content = paragraph.content(spans).mount();
        let root_font = self
            .root
            .and_then(|root| self.arena.get(root))
            .and_then(|root| root.element.state.text.current.size)
            .unwrap_or(crate::text::TextStyle::default().size);
        let Some(node) = self.arena.get_mut(parent) else {
            return;
        };
        let changed = update_content(&mut node.element.content, Some(content));
        let metrics_changed = node.element.apply_text_metrics(root_font);
        if changed.needs_layout() || metrics_changed.needs_layout() {
            self.invalidate_layout_node(parent);
        }
    }

    fn commit_scopes(&mut self, tree: &mut ElementTree, target: Option<Id>) {
        let mut placement_parents = crate::foundation::collections::FastSet::default();
        if target.is_some() {
            for region in &tree.regions.entries {
                let output = region
                    .retained
                    .or_else(|| self.scopes.get(&region.path).map(|scope| scope.output));
                if let Some((parent, _)) = output.and_then(|output| self.region_placement(output)) {
                    placement_parents.insert(parent);
                }
            }
        }
        let reused: crate::foundation::collections::FastSet<Id> =
            tree.reused_scopes.iter().copied().collect();
        let affected: crate::foundation::collections::FastSet<Id> = self
            .scopes
            .keys()
            .filter(|path| target.is_none_or(|target| self.scope_within(**path, target)))
            .copied()
            .collect();
        let retained: crate::foundation::collections::FastSet<Id> = affected
            .iter()
            .filter(|path| {
                let mut path = **path;
                loop {
                    if reused.contains(&path) {
                        break true;
                    }
                    let Some(scope) = self.scopes.get(&path) else {
                        break false;
                    };
                    path = scope.parent;
                }
            })
            .copied()
            .collect();
        let declared: crate::foundation::collections::FastSet<Id> =
            tree.scopes.iter().map(|scope| scope.path).collect();
        let removed: Vec<Id> = affected
            .difference(&retained)
            .filter(|path| !declared.contains(path))
            .copied()
            .collect();
        if target.is_some() {
            for path in &removed {
                if let Some((parent, _)) = self
                    .scopes
                    .get(path)
                    .and_then(|scope| self.region_placement(scope.output))
                {
                    placement_parents.insert(parent);
                }
            }
        }
        let mut retiring = Vec::new();
        for path in removed {
            self.task_mounts.remove(path);
            self.events.remove(path);
            if let Some(binding) = self.signals.borrow().as_ref() {
                binding.remove_scope(path);
            }
            if let Some(scope) = self.scopes.remove(&path) {
                self.regions.freeze(scope.output);
                retiring.push(scope);
            }
        }
        let parents: FastMap<Id, Id> = retiring
            .iter()
            .map(|scope| (scope.path, scope.parent))
            .collect();
        retiring.sort_by_key(|scope| {
            let mut depth = 0usize;
            let mut parent = scope.parent;
            while let Some(next) = parents.get(&parent) {
                depth += 1;
                parent = *next;
            }
            std::cmp::Reverse(depth)
        });
        self.retired_scopes.extend(retiring);
        let mut regions: Vec<RegionId> = Vec::new();
        for region in &tree.regions.entries {
            let output = match region.retained {
                Some(output) => output,
                None => self
                    .scopes
                    .get(&region.path)
                    .map(|scope| scope.output)
                    .unwrap_or_else(|| self.regions.insert()),
            };
            regions.push(output);
        }
        for (retained, region) in regions.iter().zip(&tree.regions.entries) {
            if region.retained.is_none() {
                let items = region
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        OutputItem::Element(element) => {
                            tree.output(*element).map(OutputItem::Element)
                        }
                        OutputItem::Inline(span) => Some(OutputItem::Inline(span.clone())),
                        OutputItem::Region(inner) => regions
                            .get(FrameRegions::index(*inner))
                            .copied()
                            .map(OutputItem::Region),
                    })
                    .collect::<Vec<_>>();
                self.regions.replace(*retained, items);
                self.regions
                    .set_projections(*retained, region.projections.clone());
                self.regions
                    .bind_root(*retained, region.root.and_then(|root| tree.output(root)));
            }
        }
        self.receivers
            .retain(|element, _| self.arena.get(*element).is_some());
        for (element, children) in &tree.receivers {
            if let Some(element) = tree.output(*element) {
                placement_parents.insert(element);
                self.receivers.insert(
                    element,
                    Receiver {
                        paragraph: children.paragraph.clone(),
                        projections: children.projections.clone(),
                        items: children
                            .items
                            .iter()
                            .filter_map(|item| match item {
                                OutputItem::Element(element) => {
                                    tree.output(*element).map(OutputItem::Element)
                                }
                                OutputItem::Inline(span) => Some(OutputItem::Inline(span.clone())),
                                OutputItem::Region(region) => regions
                                    .get(FrameRegions::index(*region))
                                    .copied()
                                    .map(OutputItem::Region),
                            })
                            .collect(),
                    },
                );
            }
        }
        for scope in std::mem::take(&mut tree.scopes) {
            let Some(output) = regions.get(FrameRegions::index(scope.output)).copied() else {
                continue;
            };
            if !self.scopes.contains_key(&scope.path) {
                if let Some(instance) = &scope.instance {
                    self.mounted.push((scope.path, instance.clone()));
                }
            }
            self.scopes.insert(
                scope.path,
                BuildScope {
                    path: scope.path,
                    parent: scope.parent,
                    identity_parent: scope.identity_parent,
                    position: scope.position,
                    kind: scope.kind,
                    focus: scope.focus,
                    popup: scope.popup,
                    lazy: scope.lazy,
                    props: scope.props,
                    instance: scope.instance,
                    deps: scope.deps,
                    own_deps: scope.own_deps,
                    env: scope.env,
                    provided: scope.provided,
                    component_inputs: scope.component_inputs,
                    output,
                    overlay: scope.overlay,
                    permits_inner_rebuild: scope.permits_inner_rebuild,
                },
            );
        }
        for (path, instance) in std::mem::take(&mut tree.reused_instances) {
            if let Some(scope) = self.scopes.get_mut(&path) {
                scope.instance = Some(instance);
            }
        }
        if target.is_none() {
            self.rebuild_region_placements();
        } else {
            for parent in placement_parents {
                self.refresh_region_placements_for_parent(parent);
            }
        }
    }

    fn refresh_focus_members(&mut self) {
        self.focus_members.clear();
        for scope in self.scopes.values().filter(|scope| scope.focus.is_some()) {
            let mut pending = self.regions.elements(scope.output);
            let mut members = crate::foundation::collections::FastSet::default();
            while let Some(id) = pending.pop() {
                let Some(node) = self.node(id) else {
                    continue;
                };
                if node.held || !self.popup_allows(id) || !members.insert(id) {
                    continue;
                }
                pending.extend(node.children.iter().copied());
            }
            self.focus_members.insert(scope.output, members);
        }
    }

    pub(crate) fn focus_runtime(&self) -> std::rc::Weak<()> {
        Rc::downgrade(&self.runtime)
    }

    pub(crate) fn focus_scopes(&self) -> Vec<FocusScopeInfo<'_>> {
        if self.focus_members.is_empty() {
            return Vec::new();
        }
        let mut ordered = Vec::new();
        let modal = self.modal_root();
        let interactive_popup = self.top_interactive_popup_root();
        let identity = |scope: &BuildScope| {
            let mut current = Some(scope.path);
            let activation = loop {
                let Some(scope) = current.and_then(|path| self.scopes.get(&path)) else {
                    break None;
                };
                if let Some(popup) = self.popups.get(&scope.path) {
                    break Some(popup.order);
                }
                current = Some(scope.parent);
            };
            FocusScopeId {
                region: scope.output,
                activation,
            }
        };
        for scope in self.scopes.values() {
            if !self.popup_scope_active(scope.path) {
                continue;
            }
            let Some(policy) = &scope.focus else {
                continue;
            };
            let Some(members) = self.focus_members.get(&scope.output) else {
                continue;
            };
            let mut position = vec![scope.position];
            let mut parent = None;
            let mut ancestor = scope.parent;
            while let Some(outer) = self.scopes.get(&ancestor) {
                position.push(outer.position);
                if parent.is_none() && outer.focus.is_some() {
                    parent = Some(identity(outer));
                }
                ancestor = outer.parent;
            }
            position.reverse();
            let mount = identity(scope);
            let initial_target = scope.popup.as_ref().and_then(|popup| {
                (popup.policy.menu_navigation == Some(crate::view::MenuNavigation::ActiveItem)
                    && popup.policy.initial_focus.is_none())
                .then(|| self.regions.root(scope.output))
                .flatten()
            });
            let fallback = scope.popup.as_ref().and_then(|popup| {
                ((popup.policy.modal || popup.policy.menu_navigation.is_some())
                    && popup.policy.initial_focus.is_none())
                .then(|| self.regions.root(scope.output))
                .flatten()
            });
            let automatic_entry = scope.popup.as_ref().is_none_or(|popup| {
                !matches!(
                    popup.policy.initial_focus,
                    Some(crate::view::InitialFocus::None | crate::view::InitialFocus::Target(_))
                )
            });
            let menu_constraint = scope.popup.as_ref().is_none_or(|popup| {
                popup.policy.modal
                    || popup.policy.menu_navigation.is_none()
                    || self.regions.root(scope.output).is_some_and(|root| {
                        interactive_popup.is_some_and(|top| self.element_within(top, root))
                    })
            });
            let constraint_active = menu_constraint
                && modal.is_none_or(|modal| {
                    members.contains(&modal)
                        || self
                            .regions
                            .elements(scope.output)
                            .into_iter()
                            .any(|element| self.element_within(element, modal))
                        || self.scope_within_popup(scope.path, modal)
                });
            ordered.push((
                (mount.activation, position),
                FocusScopeInfo {
                    mount,
                    parent,
                    policy,
                    members,
                    initial_target,
                    fallback,
                    automatic_entry,
                    constraint_active,
                },
            ));
        }
        ordered.sort_by(|(left, _), (right, _)| left.cmp(right));
        ordered.into_iter().map(|(_, scope)| scope).collect()
    }

    /// Build or update the tree from this update's root template.
    ///
    /// The pass counters stay crate-internal: only the tests assert on them.
    pub fn render(&mut self, root: impl Into<crate::view::View>, cx: &mut Cx<'_>) {
        self.render_with_stats(root, cx);
    }

    pub(crate) fn render_with_stats(
        &mut self,
        root: impl Into<crate::view::View>,
        cx: &mut Cx<'_>,
    ) -> RenderStats {
        self.prepare_build(cx);
        let _observation = cx.take_signal_observation();
        let checkpoint = cx.checkpoint_build();
        let mut root_reads = cx.take_root_signals();
        root_reads.extend(cx.take_root_deps());
        let pending = self.take_signal_build();
        let pending_build_scopes = pending.pending_build_scopes;
        self.force_full_build |= pending.full_build;
        if self.force_full_build {
            self.pending_build_scopes
                .extend(self.scopes.keys().copied());
        }
        if self.root.is_some() {
            self.pending_build_scopes.extend(pending_build_scopes);
            // A reused ancestor would hide a queued child whose signal reads it did not own.
            for scope in self.scopes.values() {
                if self.pending_build_scopes.contains(&scope.path) {
                    let mut parent = scope.parent;
                    while let Some(ancestor) = self.scopes.get(&parent) {
                        self.pending_build_scopes.insert(ancestor.path);
                        parent = ancestor.parent;
                    }
                }
            }
        }
        let mut tree = std::mem::take(&mut self.tree);
        tree.reset();
        // A held subtree has left its parent, so its path must not make the build skip:
        // reconcile would find no live candidate to keep.
        cx.install_reuse(self.reuse_map());
        cx.install_pending_build_scopes(std::mem::take(&mut self.pending_build_scopes));
        let region = BuildSession::new(cx, &mut tree).build_at(root.into(), 0);
        cx.clear_reuse();
        let spec_root = tree.regions.root(region).filter(|_| !tree.invalid_output);
        let Some(spec_root) = spec_root else {
            log::error!("window output requires one explicit element root");
            cx.rollback_build(checkpoint);
            self.pending_build_scopes.insert(ROOT_SCOPE);
            tree.reset();
            self.tree = tree;
            return RenderStats::default();
        };
        self.root_reads = root_reads;
        tree.set_root(spec_root);

        let identity = Identity::of_tree(&tree, spec_root);
        let route = root_route(identity);
        let mut stats = RenderStats::default();
        debug_assert!(self.mounted.is_empty(), "mount hooks must run each pass");
        match self.root {
            None => {
                self.root =
                    Some(self.insert_element(None, route, spec_root, &mut tree, cx, &mut stats));
            }
            Some(current) => {
                let same = self
                    .arena
                    .get(current)
                    .map(Identity::of_node)
                    .is_some_and(|now| now == identity);
                if same {
                    let (root, _) =
                        self.update_element(current, route, spec_root, &mut tree, cx, &mut stats);
                    self.root = Some(root);
                } else {
                    self.retire(current, &mut stats, cx);
                    self.root = Some(
                        self.insert_element(None, route, spec_root, &mut tree, cx, &mut stats),
                    );
                }
            }
        }
        self.commit_scopes(&mut tree, None);
        cx.commit_build(checkpoint);
        self.commit_popups();
        for (path, instance) in std::mem::take(&mut self.mounted) {
            if let Some(hooks) = instance.hooks() {
                cx.with_mounted_scope(path, |cx| hooks.on_mount(cx));
            }
        }
        self.style_pass(cx.style_resolver(), cx);
        self.sync_style_paint();
        self.subscribe_signals();
        self.force_full_build = false;
        tree.reset();
        self.tree = tree;
        cx.finish_signals_build();
        self.retain_resources(cx, true);
        stats
    }

    fn insert_element(
        &mut self,
        parent: Option<NodeId>,
        route: Id,
        spec_id: ElementId,
        tree: &mut ElementTree,
        cx: &mut Cx<'_>,
        stats: &mut RenderStats,
    ) -> NodeId {
        debug_assert!(
            !tree.is_reused(spec_id),
            "a reused component must have a retained node to keep"
        );
        let declare = tree.take_declare(spec_id);
        let id = self.arena.insert(NodeInit {
            inputs: declare.inputs,
            parent,
            route,
            key: declare.key,
            template: declare.template,
            element: declare.element,
            handlers: declare.handlers,
            style: declare.style,
            decl: declare.decl,
            owner: declare.owner,
            placement: declare.placement,
            env: declare.env,
        });
        // A mount starts at what its declaration states: nothing travels in.
        if let Some(node) = self.arena.get_mut(id) {
            node.reference = declare
                .reference
                .map(|reference| reference.mount(&self.runtime, id));
            node.element
                .state
                .indication
                .install(node.element.interaction.indication.as_ref(), cx.clock());
            let declared = node.element.declared_paint();
            let offset = node.element.declared_offset();
            let animated_layout = node.element.animated_layout();
            node.element.state.paint = PaintState::at(declared);
            node.element.state.layout_anim = LayoutAnimState::at(animated_layout);
            node.element.state.offsets.local = offset;
            if let Some(config) = &node.element.transition_classes
                && (self.style_frame.is_some() || config.appear)
            {
                let classes = config.enter.clone();
                node.element.state.runtime_classes = classes.active.clone();
                for class in &classes.from {
                    if !node.element.state.runtime_classes.contains(class) {
                        node.element.state.runtime_classes.push(*class);
                    }
                }
                self.entering.insert(
                    id,
                    EnterStage {
                        classes,
                        owner: std::rc::Rc::new(()),
                        phase: EnterPhase::Start(None),
                    },
                );
            }
        }
        stats.mounted += 1;
        tree.bind_output(spec_id, id);
        self.style_mounts.push(id);
        self.reconcile_children(id, tree, &declare.children, cx, stats);
        id
    }

    /// Bring one child slot up to date; returns the id it now has.
    fn update_element(
        &mut self,
        id: NodeId,
        route: Id,
        spec_id: ElementId,
        tree: &mut ElementTree,
        cx: &mut Cx<'_>,
        stats: &mut RenderStats,
    ) -> (NodeId, bool) {
        if let Some(output) = tree.reused_output(spec_id) {
            debug_assert_eq!(output, id);
            tree.bind_output(spec_id, id);
            stats.skipped += 1;
            return (id, false);
        }
        let identity = Identity::of_tree(tree, spec_id);
        let same = self
            .arena
            .get(id)
            .map(Identity::of_node)
            .is_some_and(|current| current == identity);
        if !same {
            let parent = self.arena.get(id).and_then(|node| node.parent);
            self.retire(id, stats, cx);
            return (
                self.insert_element(parent, route, spec_id, tree, cx, stats),
                true,
            );
        }

        tree.bind_output(spec_id, id);
        let changed = self.update_element_content(id, spec_id, tree, cx, stats);
        (id, changed)
    }

    fn update_element_content(
        &mut self,
        id: NodeId,
        spec_id: ElementId,
        tree: &mut ElementTree,
        cx: &mut Cx<'_>,
        stats: &mut RenderStats,
    ) -> bool {
        let declare = tree.take_declare(spec_id);

        let mut changed = false;
        let mut snapped: SmallVec<[PaintProperty; 11]> = SmallVec::new();
        if let Some(node) = self.arena.get_mut(id) {
            debug_assert_eq!(node.template, declare.template);
            debug_assert_eq!(node.key, declare.key);
            if !node
                .reference
                .as_ref()
                .is_some_and(|mounted| mounted.matches(declare.reference.as_ref()))
            {
                node.reference = declare
                    .reference
                    .map(|reference| reference.mount(&self.runtime, id));
            }
            // Handlers are behaviour, never data: they are installed every pass and must
            // not count as a change, or a fresh closure would stop every subtree skip.
            node.handlers = declare.handlers;
            node.owner = declare.owner;
            node.placement = declare.placement;
            if node.env.as_ref().map(std::sync::Arc::as_ptr)
                != declare.env.as_ref().map(std::sync::Arc::as_ptr)
            {
                node.env = declare.env;
                node.restyle = crate::style::Restyle::Match;
            }
            // A changed fact can change a descendant selector.
            if node.style != declare.style {
                node.style = declare.style;
                node.restyle = crate::style::Restyle::Match;
            }
            if node.inputs != declare.inputs {
                let values_changed = !node.inputs.same_values(&declare.inputs);
                node.inputs = declare.inputs;
                if values_changed {
                    node.restyle = node.restyle.max(crate::style::Restyle::Recascade);
                }
            }
            if node.decl != declare.decl {
                node.decl = declare.decl;
                node.restyle = node.restyle.max(crate::style::Restyle::Lower);
            }

            let new = declare.element;
            if node.element.virtual_layout != new.virtual_layout
                && !node
                    .element
                    .virtual_layout
                    .zip(new.virtual_layout)
                    .is_some_and(|(previous, next)| previous.same_constraints(next))
            {
                node.element.state.layout.dirty = true;
                changed = true;
            }
            node.element.virtual_layout = new.virtual_layout;
            node.element
                .state
                .indication
                .install(new.interaction.indication.as_ref(), cx.clock());
            node.element.transition_classes = new.transition_classes.clone();
            // The style pass folds these declarations over the base; only a node with
            // neither is finished here.
            let folds = node.style_record.is_some() || node.decl.is_some();
            let element = &mut node.element;
            // Compare the fresh declaration against the builder's previous one, not the
            // sheet-folded result: folding runs after this pass, so the folded values are
            // not what the declaration stated.
            let layout_moved = !new.layout.same_sizing(&element.inline_layout);
            let offset_moved = new.layout.offset != element.inline_layout.offset;
            let visual_moved = new.paint != element.inline_paint || offset_moved;
            // The declaration states the target: a property with a clock travels from
            // what is on screen, one without lands at once, as the element tree does.
            let declared = new.declared_paint();
            let transitions = new.declared_transitions();
            let content_changed = update_content(&mut element.content, new.content);
            let authored_changed = element.inline_text != new.inline_text
                || element.inline_paint.color != new.inline_paint.color
                || element.inline_layout.placement.position != new.inline_layout.placement.position;
            element.inline_text = new.inline_text;
            if authored_changed {
                node.restyle = node.restyle.max(crate::style::Restyle::Recascade);
            }
            element.inline_layout = new.layout;
            element.inline_paint = new.paint;
            // A node the declarations do not reach keeps its layout as the resolved one;
            // otherwise leaving the previous result lets the style pass fold and compare.
            if !folds {
                element.layout = element.inline_layout.clone();
                element.paint = element.inline_paint.clone();
            }
            let interaction_moved = element.inline_interaction != new.interaction;
            if interaction_moved {
                // The base moved, so the sheet's cursor and pointer values must be folded
                // over it again; an unchanged base keeps the lowering already applied.
                element.inline_interaction = new.interaction.clone();
                element.interaction = new.interaction;
            }

            if visual_moved {
                for property in PaintProperty::ALL {
                    if !property.differs(&element.state.paint.target, &declared) {
                        continue;
                    }
                    match transitions.get(property) {
                        Some(spec) => {
                            if element.state.paint.retarget(property, &declared, spec) {
                                snapped.push(property);
                            }
                        }
                        None => {
                            property.assign(&mut element.state.paint.current, &declared);
                            property.assign(&mut element.state.paint.target, &declared);
                            if element.state.paint.spec(property).is_some() {
                                element.state.paint.set_spec(property, None);
                                snapped.push(property);
                            }
                        }
                    }
                }
            }
            if offset_moved {
                element.state.offsets.local = element.inline_layout.offset;
            }
            if layout_moved || content_changed.needs_layout() {
                element.state.layout.dirty = true;
                changed = true;
            }
            if layout_moved || visual_moved || interaction_moved || !content_changed.is_empty() {
                node.restyle = node.restyle.max(crate::style::Restyle::Lower);
            }
        }
        if !snapped.is_empty()
            && let Some(animation) = self.arena.get(id).map(animation_id)
        {
            // The spec is gone, so the stored leg is stale: the next advance drops it.
            for property in snapped {
                self.paint_resets.push((animation, property));
            }
        }

        if self.reconcile_children(id, tree, &declare.children, cx, stats)
            && !matches!(
                self.node(id).and_then(|node| node.element.virtual_layout),
                Some(crate::view::lazy::VirtualLayout::Extent(_))
            )
        {
            changed = true;
        }
        if changed {
            stats.updated += 1;
            self.invalidate_layout_node(id);
        }
        changed
    }

    /// Resolve the styles this pass needs and lower them, in one walk.
    ///
    /// A node keeps the style it resolved and the parent snapshot it read, so an
    /// element whose facts, routed state, parent snapshot, sheet set, provider values
    /// and viewport are unchanged keeps its lowered groups without a selector match.
    fn style_pass(&mut self, resolver: Option<&dyn crate::style::StyleResolver>, cx: &Cx<'_>) {
        use crate::reactive::signal::SignalStamp;
        use crate::style::{
            Restyle, SelectorReads, StyleInput, StyleRecord, StyleTree, StyleTreeNode,
        };
        use crate::view::{StateSet, WidgetState};

        // Every path that runs the pass reads the pending provider values, so the
        // request is satisfied here; leaving it set would ask for another frame forever.
        if let Some(binding) = self.signals.borrow().as_ref() {
            binding.take_style();
        }
        let style_clock = cx.signals().map_or(0, |store| store.borrow().clock());
        let mut sources = crate::foundation::collections::FastSet::default();
        let Some(root) = self.root else {
            self.style_tree = None;
            if let Some(binding) = self.signals.borrow().as_ref() {
                binding.replace_styles(sources, style_clock);
            }
            return;
        };
        // These reads belong to the style records, not to the app's root function.
        let _pause = cx.pause_recording();
        let viewport = crate::foundation::geom::Size::new(cx.width() as f32, cx.height() as f32);
        let root_env = cx.style_env().cloned().or_else(|| cx.env.clone());
        // The viewport and the root layer feed every selector; they are compared as
        // one frame stamp. Provider writes are compared per record instead.
        let frame_moved = match &self.style_frame {
            None => true,
            Some((size, layer)) => {
                *size != viewport
                    || !match (layer, &root_env) {
                        (None, None) => true,
                        (Some(stored), Some(current)) => std::sync::Arc::ptr_eq(stored, current),
                        _ => false,
                    }
            }
        };
        self.style_frame = Some((viewport, root_env.clone()));
        let all = frame_moved;

        let mut nodes = Vec::new();
        let mut pending = vec![(root, false)];
        while let Some((id, parent_disabled)) = pending.pop() {
            let Some(node) = self.arena.get(id).filter(|node| !node.held) else {
                continue;
            };
            let disabled = parent_disabled
                || node.element.interaction.disabled
                || node.element.interaction.unavailable
                || node
                    .decl
                    .as_ref()
                    .and_then(|decl| decl.interaction.disabled)
                    .unwrap_or(false);
            let mut facts = node.style.clone().unwrap_or_default();
            for class in &node.element.state.runtime_classes {
                facts.set_class(*class, true);
            }
            let route = node.route;
            let mut state = WidgetState {
                hovered: cx.hovered_within(route) || cx.hovered() == Some(route),
                pressed: cx.pressed_within(route) || cx.pressed() == Some(route),
                focused: cx.focused() == Some(route),
                focus_visible: cx.focus_visible() && cx.focused() == Some(route),
                disabled: cx.is_disabled(route) || disabled,
            }
            .states()
            .union(node.inputs.resolve_states(facts.states).into());
            if let Some(content) = &node.element.content {
                let (owned, presented) = content.presentation_states();
                state = state.without(owned.into()).union(presented.into());
            }
            let writable = !state.contains(StateSet::DISABLED)
                && node
                    .element
                    .content
                    .as_ref()
                    .and_then(|content| content.editor())
                    .is_some_and(|editor| !editor.read_only());
            state = state.union(if writable {
                StateSet::READ_WRITE
            } else {
                StateSet::READ_ONLY
            });
            if node.element.interaction.semantics.invalid == Some(true) {
                state = state.union(StateSet::INVALID);
            }
            if let Some(parent) = node.parent.and_then(|parent| self.arena.get(parent)) {
                let mut siblings = parent
                    .children
                    .iter()
                    .filter(|id| self.arena.get(**id).is_some_and(|node| !node.held));
                if siblings.next() == Some(&id) {
                    state = state.union(StateSet::FIRST_CHILD);
                }
                if parent
                    .children
                    .iter()
                    .rev()
                    .find(|id| self.arena.get(**id).is_some_and(|node| !node.held))
                    == Some(&id)
                {
                    state = state.union(StateSet::LAST_CHILD);
                }
            }
            let children: Vec<_> = node
                .children
                .iter()
                .copied()
                .filter(|id| self.arena.get(*id).is_some_and(|node| !node.held))
                .collect();
            pending.extend(children.iter().rev().map(|child| (*child, disabled)));
            nodes.push(StyleTreeNode {
                id,
                parent: node.parent,
                children,
                facts,
                state,
            });
        }
        let tree = StyleTree::new(nodes);
        let mut environments: Vec<Option<std::sync::Arc<crate::env::Env>>> = Vec::new();
        // (node, exiting, an ancestor's rematch reaches this subtree)
        let mut stack: Vec<(NodeId, bool, bool)> = vec![(root, false, all)];
        while let Some((id, exiting, dirty)) = stack.pop() {
            if exiting {
                environments.pop();
                continue;
            }
            let formatting = self.arena.get(id).map(|node| {
                if node.held {
                    return node.formatting;
                }
                let atomic_inline = node
                    .parent
                    .and_then(|parent| self.arena.get(parent))
                    .filter(|parent| parent.children.contains(&id))
                    .and_then(|parent| parent.element.content.as_ref())
                    .is_some_and(|content| content.has_inline_holder(node.route));
                crate::style::FormattingContext { atomic_inline }
            });
            if let (Some(node), Some(formatting)) = (self.arena.get_mut(id), formatting) {
                node.formatting = formatting;
            }
            let Some(node) = self.arena.get(id) else {
                continue;
            };
            if node.held {
                continue;
            }
            let children = node.children.clone();
            let interaction =
                node.element.interaction.disabled || node.element.interaction.unavailable;
            let parent = node.parent;
            let inline = node.decl.clone();
            let parent_disabled = parent
                .and_then(|parent| self.arena.get(parent))
                .is_some_and(|parent| parent.element.state.inherited.disabled);
            let disabled = parent_disabled
                || interaction
                || inline
                    .as_ref()
                    .and_then(|decl| decl.interaction.disabled)
                    .unwrap_or(false);
            let inputs = node.inputs.clone();
            if let Some(store) = cx.signals() {
                inputs.sources(store, &mut sources);
            }
            let authored = node.element.authored_style();
            let formatting = node.formatting;
            let selector_reads = SelectorReads::default();
            let Some(element) = tree.element(id, &selector_reads) else {
                continue;
            };
            let mark = node.restyle;
            let needs = node.element.style_needs();
            let parts = node
                .element
                .content
                .as_ref()
                .map_or(&[][..], |content| content.style_parts());
            let inherited_env = environments.last().cloned().flatten();
            let env = node
                .env
                .clone()
                .or(inherited_env)
                .or_else(|| root_env.clone());
            let state = {
                let reads = SelectorReads::default();
                element.with_reads(&reads).state()
            };
            // The snapshot the parent resolved earlier in this same walk. Without a
            // resolver there is no record to read and none is written.
            let parent_snapshot = resolver
                .and_then(|_| parent)
                .and_then(|parent| self.arena.get(parent))
                .and_then(|parent| parent.style_record.as_ref())
                .map(|record| std::rc::Rc::clone(&record.resolved));
            let record = resolver
                .and_then(|_| self.arena.get(id))
                .and_then(|node| node.style_record.as_ref());
            let record_resolved = record.map(|record| std::rc::Rc::clone(&record.resolved));
            let record_state = record.map(|record| record.state);
            let record_parent = record
                .and_then(|record| record.parent.as_ref())
                .map(std::rc::Rc::clone);
            // A provider write is seen by the records that peeked that cell, so only
            // its readers restyle.
            let providers_changed =
                record.is_some_and(|record| record.providers.iter().any(SignalStamp::changed));
            let inputs_changed =
                record.is_some_and(|record| record.inputs.iter().any(SignalStamp::changed));
            let formatting_changed = record.is_some_and(|record| record.formatting != formatting);
            let selectors_changed =
                record.is_some_and(|record| !record.selectors.is_valid(element));
            let state_changed = record_state.is_some_and(|previous| previous != state);
            let parent_changed = match (&record_parent, &parent_snapshot) {
                (None, None) => false,
                (Some(stored), Some(current)) => !std::rc::Rc::ptr_eq(stored, current),
                _ => true,
            };
            let match_needed = all
                || dirty
                || record_resolved.is_none()
                || state_changed
                || parent_changed
                || providers_changed
                || inputs_changed
                || formatting_changed
                || selectors_changed
                || mark == Restyle::Recascade
                || mark == Restyle::Match;
            let reuse = !match_needed && mark == Restyle::None;
            // A fact, state or provider value a descendant selector may name forces
            // the subtree to rematch; a moved parent snapshot only makes each child
            // cascade again.
            let subtree =
                dirty || all || state_changed || providers_changed || mark == Restyle::Match;

            if !reuse {
                // A fold without a match re-applies what the last resolve lowered.
                let record_lowered = if match_needed {
                    None
                } else {
                    record.map(|record| record.lowered.clone())
                };
                let record_providers = if match_needed {
                    None
                } else {
                    record.map(|record| record.providers.clone())
                };
                let record_inputs = if match_needed {
                    None
                } else {
                    record.map(|record| record.inputs.clone())
                };
                let previous_selectors = record
                    .map(|record| record.selectors.clone())
                    .unwrap_or_default();
                let (resolved, sink, providers, input_stamps) = if match_needed {
                    let mut sink = crate::style::StyleSink::default();
                    let mut reads: Vec<SignalStamp> = Vec::new();
                    let mut input_reads: Vec<SignalStamp> = Vec::new();
                    let resolved = resolver.map(|resolver| {
                        let input = StyleInput {
                            parts,
                            formatting,
                            authored: &authored,
                            inputs: &inputs,
                            input_reads: &mut input_reads,
                            element,
                            env: env.as_ref(),
                            reads: &mut reads,
                            viewport,
                            parent: parent_snapshot.as_ref(),
                            needs,
                        };
                        resolver.style(input, &mut sink)
                    });
                    (resolved, sink, reads.into(), input_reads.into())
                } else {
                    (
                        record_resolved,
                        record_lowered.unwrap_or_else(crate::style::StyleSink::default),
                        record_providers.unwrap_or_default(),
                        record_inputs.unwrap_or_default(),
                    )
                };
                let mut layout_moved = false;
                let mut content_changes = crate::ContentChanges::empty();
                if let Some(element) = self.arena.get_mut(id).map(|node| &mut node.element) {
                    // Rebuild from the builder's groups, then lower: a value the sheet
                    // stopped stating leaves nothing behind, and the inline declaration
                    // writes last.
                    let before = element.layout.clone();
                    element.reset_to_inline();
                    crate::style::lower(element, &sink);
                    element.overlay_inline_text();
                    if let Some(inline) = &inline {
                        apply_view_decl(element, inline);
                    }
                    layout_moved = !element.layout.same_sizing(&before);
                    content_changes = element.settle_content(&sink, inline.as_ref());
                }
                if layout_moved || content_changes.needs_layout() {
                    self.invalidate_layout_node(id);
                }
                if let Some(slot) = self.arena.get_mut(id) {
                    slot.style_record = resolved.map(|resolved| StyleRecord {
                        selectors: if match_needed {
                            selector_reads.finish()
                        } else {
                            previous_selectors
                        },
                        formatting,
                        inputs: input_stamps,
                        resolved,
                        parent: parent_snapshot,
                        state,
                        providers,
                        lowered: sink,
                    });
                }
            }
            if let Some(slot) = self.arena.get_mut(id) {
                slot.restyle = Restyle::None;
                slot.element.state.inherited.disabled = disabled;
                if let (Some(record), Some(store)) = (&slot.style_record, cx.signals()) {
                    sources.extend(
                        record
                            .providers
                            .iter()
                            .chain(record.inputs.iter())
                            .filter_map(|stamp| stamp.source_in(store)),
                    );
                }
            }
            environments.push(env);
            stack.push((id, true, subtree));
            for child in children.into_iter().rev() {
                stack.push((child, false, subtree));
            }
        }
        if let Some(binding) = self.signals.borrow().as_ref() {
            binding.replace_styles(sources, style_clock);
        }
        self.style_tree = Some(tree);
    }

    /// Retarget travelling intrinsic endpoints after layout measures changed content.
    pub fn refresh_intrinsic_transitions(&mut self) -> bool {
        let mut changed = Vec::new();
        for node in self.arena.iter_mut().filter(|node| !node.held) {
            let layout = &node.element.state.layout;
            let Some(measure) = layout.last_measure else {
                continue;
            };
            let inset =
                if node.element.layout.box_model.sizing == crate::layout::BoxSizing::BorderBox {
                    layout.used_inset.top + layout.used_inset.bottom
                } else {
                    0.0
                };
            if node
                .element
                .state
                .layout_anim
                .refresh_intrinsic_height(measure.result.content.h + inset)
            {
                changed.push(node.id);
            }
        }
        for id in &changed {
            self.invalidate_layout_node(*id);
        }
        !changed.is_empty()
    }

    /// Retarget paint after the style pass, which runs after the ordinary element diff.
    fn sync_style_paint(&mut self) {
        let style_mounts_changed = !self.style_mounts.is_empty();
        let mut layout_transition_changed = false;
        for id in std::mem::take(&mut self.style_mounts) {
            if let Some(node) = self.arena.get_mut(id) {
                let declared = node.element.declared_paint();
                let offset = node.element.declared_offset();
                let declared_text = node.element.declared_text();
                let animated_layout = node.element.animated_layout();
                node.element.state.paint = PaintState::at(declared);
                node.element.state.offsets.local = offset;
                node.element.state.text = TextState::at(declared_text);
                node.element.state.layout_anim = LayoutAnimState::at(animated_layout);
                node.element.state.layout.dirty = true;
            }
        }
        let mut snapped: SmallVec<[(Id, PaintProperty); 11]> = SmallVec::new();
        let mut text_snapped: SmallVec<[NodeId; 8]> = SmallVec::new();
        let mut layout_snapped: SmallVec<[(Id, LayoutProperty); 18]> = SmallVec::new();
        let mut stage_owners = FastMap::default();
        let mut leave_start = crate::foundation::collections::FastSet::default();
        let has_stage = self
            .entering
            .values()
            .any(|stage| matches!(stage.phase, EnterPhase::Target))
            || !self.leaving.is_empty();
        if has_stage {
            for node in self.arena.iter() {
                let mut ancestor = Some(node.id);
                while let Some(id) = ancestor {
                    if let Some(stage) = self.leaving.get(&id) {
                        match stage.phase {
                            LeavePhase::Start(_) => {
                                leave_start.insert(node.id);
                            }
                            LeavePhase::Target => {
                                stage_owners.insert(node.id, std::rc::Rc::clone(&stage.owner));
                            }
                            LeavePhase::Running => {}
                        }
                        break;
                    }
                    if let Some(stage) = self.entering.get(&id)
                        && matches!(stage.phase, EnterPhase::Target)
                    {
                        stage_owners.insert(node.id, std::rc::Rc::clone(&stage.owner));
                        break;
                    }
                    if self.entering.contains_key(&id) {
                        break;
                    }
                    ancestor = self.arena.get(id).and_then(|node| node.parent);
                }
            }
        }
        self.nodes_by_id.clear();
        for node in self.arena.iter_mut() {
            self.nodes_by_id.entry(node.route).or_insert(node.id);
            if let Some(id) = node.style.as_ref().and_then(|facts| facts.node_id) {
                self.nodes_by_id.entry(id).or_insert(node.id);
            }
            if leave_start.contains(&node.id) {
                continue;
            }
            let declared = node.element.declared_paint();
            let owner = stage_owners.get(&node.id);
            let transitions = node.element.declared_transitions();
            for property in PaintProperty::ALL {
                let removed = transitions.get(property).is_none()
                    && node.element.state.paint.spec(property).is_some();
                if !removed && !property.differs(&node.element.state.paint.target, &declared) {
                    continue;
                }
                match transitions.get(property) {
                    Some(spec) => {
                        if node.element.state.paint.retarget(property, &declared, spec) {
                            snapped.push((animation_id(node), property));
                        }
                        if let Some(owner) = owner {
                            node.element.state.paint.claim(property, owner);
                        }
                    }
                    None => {
                        property.assign(&mut node.element.state.paint.current, &declared);
                        property.assign(&mut node.element.state.paint.target, &declared);
                        if node.element.state.paint.spec(property).is_some() {
                            node.element.state.paint.set_spec(property, None);
                            snapped.push((animation_id(node), property));
                        }
                    }
                }
            }
            let declared_text = node.element.declared_text();
            let text_transitions = node.element.declared_text_transitions();
            let before_text = node.element.state.text.current;
            for property in TextProperty::ALL {
                let removed = text_transitions.get(property).is_none()
                    && node.element.state.text.spec(property).is_some();
                if !removed && !property.differs(&node.element.state.text.target, &declared_text) {
                    continue;
                }
                match text_transitions.get(property) {
                    Some(spec) => {
                        node.element
                            .state
                            .text
                            .retarget(property, &declared_text, spec);
                        if let Some(owner) = owner {
                            node.element.state.text.claim(property, owner);
                        }
                    }
                    None => {
                        if node.element.state.text.spec(property).is_some() {
                            self.text_resets.push((animation_id(node), property));
                        }
                        node.element.state.text.snap(property, &declared_text);
                    }
                }
            }
            if node.element.state.text.current != before_text {
                text_snapped.push(node.id);
            }
            let declared_layout = node.element.animated_layout();
            let layout_transitions = node.element.declared_layout_transitions();
            for property in LayoutProperty::ALL {
                let removed = layout_transitions.get(property).is_none()
                    && node.element.state.layout_anim.spec(property).is_some();
                if !removed
                    && !property.differs(&node.element.state.layout_anim.target, &declared_layout)
                {
                    continue;
                }
                node.element.state.layout.dirty = true;
                layout_transition_changed = true;
                match layout_transitions.get(property) {
                    Some(spec) => {
                        if property == LayoutProperty::Height {
                            let layout = &node.element.state.layout;
                            let edges = layout.used_inset.top + layout.used_inset.bottom;
                            let border_box = node.element.layout.box_model.sizing
                                == crate::layout::BoxSizing::BorderBox;
                            let inset = if border_box { 0.0 } else { edges };
                            let content = layout
                                .last_measure
                                .map_or(0.0, |measure| measure.result.content.h);
                            node.element.state.layout_anim.retarget_height(
                                &declared_layout,
                                spec,
                                node.element.layout.interpolate_size,
                                (layout.border_box.size.h - inset).max(0.0),
                                content + if border_box { edges } else { 0.0 },
                            );
                        } else {
                            node.element.state.layout_anim.retarget(
                                property,
                                &declared_layout,
                                spec,
                            );
                        }
                        if let Some(owner) = owner {
                            node.element.state.layout_anim.claim(property, owner);
                        }
                    }
                    None => {
                        if node.element.state.layout_anim.spec(property).is_some() {
                            layout_snapped.push((animation_id(node), property));
                        }
                        node.element
                            .state
                            .layout_anim
                            .snap(property, &declared_layout);
                    }
                }
            }
        }
        if style_mounts_changed || layout_transition_changed {
            self.mark_layout_revision();
        }
        self.paint_resets.extend(snapped);
        self.layout_resets.extend(layout_snapped);
        for stage in self.entering.values_mut() {
            if matches!(stage.phase, EnterPhase::Target) {
                stage.phase = EnterPhase::Running;
            }
        }
        for stage in self.leaving.values_mut() {
            if matches!(stage.phase, LeavePhase::Target) {
                stage.phase = LeavePhase::Running;
            }
        }
        // A snap lands at once even when the leg it replaced was still travelling, so
        // the content has to be told; the frame loop advances before it solves.
        for id in text_snapped {
            let root_font = self
                .root
                .and_then(|root| self.arena.get(root))
                .and_then(|root| root.element.state.text.current.size)
                .unwrap_or(crate::text::TextStyle::default().size);
            let Some(node) = self.arena.get_mut(id) else {
                continue;
            };
            if node.element.apply_text_metrics(root_font).needs_layout() {
                self.invalidate_layout_node(id);
            }
        }
        self.rebuild_frame_indexes();
        self.rebuild_lazy_indexes();
        self.rebuild_projections();
    }

    fn reconcile_children(
        &mut self,
        parent: NodeId,
        tree: &mut ElementTree,
        children: &[ElementId],
        cx: &mut Cx<'_>,
        stats: &mut RenderStats,
    ) -> bool {
        let old_children: SmallVec<[NodeId; 8]> = self
            .arena
            .get(parent)
            .map(|node| node.children.clone())
            .unwrap_or_default();
        let (new_children, changed) =
            self.reconcile_output(parent, &old_children, tree, children, 0, cx, stats);
        self.arena.set_children(parent, new_children);
        self.sync_paint_children(parent);
        if changed
            && !matches!(
                self.node(parent)
                    .and_then(|node| node.element.virtual_layout),
                Some(crate::view::lazy::VirtualLayout::Extent(_))
            )
        {
            self.invalidate_layout_node(parent);
        }
        changed
    }

    fn reconcile_output(
        &mut self,
        parent: NodeId,
        old_children: &[NodeId],
        tree: &mut ElementTree,
        children: &[ElementId],
        start: usize,
        cx: &mut Cx<'_>,
        stats: &mut RenderStats,
    ) -> (SmallVec<[NodeId; 8]>, bool) {
        let parent_route = self
            .arena
            .get(parent)
            .map(|node| node.route)
            .unwrap_or_default();

        let mut keyed: FastMap<Id, NodeId> = FastMap::default();
        let mut unkeyed: VecDeque<NodeId> = VecDeque::new();
        for child in old_children.iter().copied() {
            let Some(node) = self.arena.get(child) else {
                continue;
            };
            match (node.placement != ROOT_SCOPE)
                .then_some(node.placement)
                .or(node.key)
            {
                Some(key) => {
                    debug_assert!(!keyed.contains_key(&key), "two siblings share one key");
                    keyed.insert(key, child);
                }
                None => unkeyed.push_back(child),
            }
        }

        let mut new_children: SmallVec<[NodeId; 8]> = SmallVec::new();
        let mut changed = false;
        for (position, spec_id) in children.iter().copied().enumerate() {
            let identity = Identity::of_tree(tree, spec_id);
            let route = child_route(parent_route, identity, (start + position) as u32);
            let placement = tree.placement_of(spec_id);
            let candidate = match (placement != ROOT_SCOPE)
                .then_some(placement)
                .or(identity.key)
            {
                Some(key) => keyed.remove(&key),
                None => unkeyed.pop_front(),
            };
            let child = match candidate {
                Some(candidate)
                    if self
                        .arena
                        .get(candidate)
                        .map(Identity::of_node)
                        .is_some_and(|current| current == identity) =>
                {
                    stats.reused += 1;
                    let (child, child_changed) =
                        self.update_element(candidate, route, spec_id, tree, cx, stats);
                    changed |= child_changed;
                    child
                }
                Some(candidate) => {
                    self.retire(candidate, stats, cx);
                    self.insert_element(Some(parent), route, spec_id, tree, cx, stats)
                }
                None => self.insert_element(Some(parent), route, spec_id, tree, cx, stats),
            };
            new_children.push(child);
        }

        for (_, child) in keyed.drain() {
            self.retire(child, stats, cx);
        }
        for child in unkeyed.drain(..) {
            self.retire(child, stats, cx);
        }

        if old_children != new_children.as_slice() {
            changed = true;
        }
        (new_children, changed)
    }

    fn retire(&mut self, id: NodeId, stats: &mut RenderStats, cx: &mut Cx<'_>) {
        let mut pending = vec![id];
        while let Some(node) = pending.pop().and_then(|id| self.arena.get_mut(id)) {
            if let Some(regions) = self.region_placement_keys.remove(&node.id) {
                for region in regions {
                    self.region_placements.remove(&region);
                }
            }
            node.element.state.indication.install(None, cx.clock());
            node.reference = None;
            pending.extend(node.children.iter().copied());
            if let Some(editor) = node
                .element
                .content
                .as_ref()
                .and_then(|content| content.editor())
            {
                editor.set_focused(false);
            }
        }
        let parent = self.arena.get(id).and_then(|node| node.parent);
        let root_font = self
            .root
            .and_then(|root| self.arena.get(root))
            .and_then(|node| node.element.state.text.current.size)
            .unwrap_or(crate::text::TextStyle::default().size);
        let root_target_font = self
            .root
            .and_then(|root| self.arena.get(root))
            .and_then(|node| node.element.state.text.target.size)
            .unwrap_or(crate::text::TextStyle::default().size);
        let frozen_style_parent = parent
            .and_then(|parent| self.arena.get(parent))
            .map(|node| {
                let mut display = crate::style::DisplayStyle::of(
                    &node.element.state,
                    root_font,
                    root_target_font,
                );
                display.freeze_origins();
                Box::new(display)
            });
        let mut leave = self.leave_stage(id, cx);
        let paint_shell = leave.is_none() && self.has_leaving_descendant(id);
        let interrupted = self.entering.remove(&id).is_some();
        if let Some(stage) = &mut leave {
            if interrupted {
                stage.phase = LeavePhase::Target;
            }
        }
        if let Some(parent) = parent
            && !self.paint_children.contains_key(&parent)
            && let Some(node) = self.arena.get(parent)
        {
            self.paint_children.insert(parent, node.children.clone());
        }
        if let Some(parent) = parent
            && let Some(node) = self.arena.get_mut(parent)
            && let Some(index) = node.children.iter().position(|child| *child == id)
        {
            node.children.remove(index);
        }

        if let Some(node) = self.arena.get_mut(id)
            && !node.held
        {
            node.held = true;
            node.frozen_style_parent = frozen_style_parent;
            node.paint_shell = paint_shell;
            if let Some(classes) = leave.as_ref().map(|stage| &stage.classes) {
                node.element.state.runtime_classes = classes.active.clone();
                let leading = if matches!(
                    leave.as_ref().map(|stage| &stage.phase),
                    Some(LeavePhase::Target)
                ) {
                    &classes.to
                } else {
                    &classes.from
                };
                for class in leading {
                    if !node.element.state.runtime_classes.contains(class) {
                        node.element.state.runtime_classes.push(*class);
                    }
                }
            }
            if parent.is_none() && !self.outgoing_roots.contains(&id) {
                self.outgoing_roots.push(id);
            }
            self.retired_resources
                .insert(id, std::rc::Rc::clone(&self.resources));
            self.held.push(id);
            stats.retired += 1;
        }
        if let Some(stage) = leave {
            self.leaving.insert(id, stage);
            self.resolve_leave_tree(id, cx);
        }
    }
}

fn set_axis_length(axis: &mut AxisSize, length: Len) -> bool {
    let hint = match length {
        Len::Px(value) => value,
        _ => 0.0,
    };
    let changed = axis.sizing != Sizing::Definite(length.clone()) || axis.hint != hint;
    axis.sizing = Sizing::Definite(length);
    axis.hint = hint;
    changed
}

fn set_inset_side(insets: &mut LenInsets, side: BoxSide, length: Len) -> bool {
    let slot = match side {
        BoxSide::Left => &mut insets.left,
        BoxSide::Top => &mut insets.top,
        BoxSide::Right => &mut insets.right,
        BoxSide::Bottom => &mut insets.bottom,
    };
    if *slot == length {
        return false;
    }
    *slot = length;
    true
}

impl Default for Reconciler {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Reconciler {
    fn drop(&mut self) {
        self.events.close();
        self.task_mounts.close();
    }
}

#[cfg(test)]
mod tests {
    use crate::view::{TestBuild, test_declaration};
    use crate::{Interactive, Keyed, NodeElement, ParentElement, Styled};
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::content::ParagraphState;
    use crate::reactive::anim::AnimStore;
    use crate::tree::element::{div, text};
    use crate::view::Children;

    #[test]
    fn broken_lazy_receivers_reject_the_batch_before_running_recipes() {
        use crate::{Constraints, LayoutEngine, LazyViewport, Size, ViewportContent};

        for fault in ["scope", "receiver", "root"] {
            let calls = Rc::new(std::cell::Cell::new(0));
            let observed = Rc::clone(&calls);
            let viewport =
                LazyViewport::new((), move |_: &(), snapshot: &crate::ViewportSnapshot| {
                    observed.set(observed.get() + 1);
                    Ok(ViewportContent {
                        extent: snapshot.size,
                        slots: Vec::new(),
                    })
                })
                .width(100.0)
                .height(40.0);
            let mut reconciler = Reconciler::new();
            let mut animation = AnimStore::new();
            let mut cx = Cx::new(&mut animation, 0, 100, 40, 0.0, 0.0, 1.0, None);
            reconciler.render(viewport, &mut cx);
            let root = reconciler.root().unwrap();
            let mut engine = crate::layout::taffy::TaffyLayout::new(
                crate::layout::engine::MonospaceMeasure::default(),
            );
            engine.solve(
                &mut reconciler,
                root,
                Constraints::loose(Size::new(100.0, 40.0)),
            );
            assert_eq!(reconciler.realize_viewports(&mut cx, 1.0, &[]), Ok(true));
            engine.solve(
                &mut reconciler,
                root,
                Constraints::loose(Size::new(100.0, 40.0)),
            );
            let boundary = reconciler
                .scopes
                .values()
                .find(|scope| scope.lazy.is_some())
                .unwrap()
                .clone();
            let content = reconciler
                .scopes
                .values()
                .find(|scope| scope.parent == boundary.path && scope.kind == ScopeKind::LazyContent)
                .unwrap()
                .clone();
            let removed_scope =
                (fault == "scope").then(|| reconciler.scopes.remove(&content.path).unwrap());
            let removed_receiver =
                (fault == "receiver").then(|| reconciler.receivers.remove(&root).unwrap());
            if fault == "root" {
                reconciler.regions.bind_root(boundary.output, None);
            }
            assert_eq!(
                reconciler.realize_viewports(&mut cx, 1.0, &[]),
                Err(crate::ViewportBuildError::ContentUnavailable),
                "{fault}: unchanged snapshots cannot hide broken structure"
            );
            assert_eq!(
                reconciler.realize_viewports(&mut cx, 2.0, &[]),
                Err(crate::ViewportBuildError::ContentUnavailable),
                "{fault}: stale snapshots must fail before the recipe runs"
            );
            assert_eq!(
                calls.get(),
                1,
                "{fault}: failed preflight cannot run recipes"
            );
            assert!(!reconciler.viewports_ready_for_paint(1.0, &[]), "{fault}");
            if let Some(scope) = removed_scope {
                reconciler.scopes.insert(scope.path, scope);
            }
            if let Some(receiver) = removed_receiver {
                reconciler.receivers.insert(root, receiver);
            }
            if fault == "root" {
                reconciler.regions.bind_root(boundary.output, Some(root));
            }
            assert_eq!(reconciler.realize_viewports(&mut cx, 2.0, &[]), Ok(true));
            assert_eq!(calls.get(), 2, "{fault}: repair permits normal realization");
        }
    }

    #[test]
    fn clean_pending_layout_queries_reuse_the_layout_revision() {
        use crate::{Constraints, LayoutEngine, Size};

        let mut reconciler = Reconciler::new();
        with_cx(|cx| reconciler.render(div().fill(), cx));
        let root = reconciler.root().unwrap();
        let mut engine = crate::layout::taffy::TaffyLayout::new(
            crate::layout::engine::MonospaceMeasure::default(),
        );
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(100.0, 40.0)),
        );

        let scans = reconciler.layout_pending_scans.get();
        assert!(!reconciler.has_pending_layout());
        assert_eq!(
            reconciler.layout_pending_scans.get(),
            scans,
            "a solved revision must not scan the mounted tree"
        );

        reconciler.invalidate_layout_node(root);
        assert!(reconciler.has_pending_layout());
        assert_eq!(reconciler.layout_pending_scans.get(), scans + 1);
        let virtual_scans = reconciler.virtual_layout_pending_scans.get();
        assert!(!reconciler.has_pending_virtual_layout());
        assert_eq!(
            reconciler.virtual_layout_pending_scans.get(),
            virtual_scans,
            "without a lazy boundary the virtual query cannot scan layout nodes"
        );

        crate::layout::engine::LayoutStore::set_layout_clean(&mut reconciler);
        assert!(!reconciler.has_pending_layout());
        assert_eq!(
            reconciler.layout_pending_scans.get(),
            scans + 1,
            "closing the new revision must restore the short-circuit"
        );
    }

    #[test]
    fn committed_node_ids_and_routes_use_the_direct_lookup_index() {
        let target = Id::str("indexed-target");
        let mut reconciler = Reconciler::new();
        with_cx(|cx| {
            reconciler.render(div().fill().child(div().node_id(target)), cx);
        });

        let fallbacks = reconciler.node_id_fallbacks.get();
        let node = reconciler.find_node_by_id(target).expect("author node id");
        let route = reconciler.node(node).expect("target node").route;
        assert_eq!(reconciler.find_node_by_id(route), Some(node));
        assert_eq!(
            reconciler.node_id_fallbacks.get(),
            fallbacks,
            "committed author ids and routes must not scan the arena"
        );
    }

    #[test]
    fn frame_indexes_follow_the_live_scroll_and_editor_nodes() {
        use crate::{Clip, Overflow, Sense};

        let scroller = Id::str("indexed-scroller");
        let mut reconciler = Reconciler::new();
        with_cx(|cx| {
            reconciler.render(
                div()
                    .child(div())
                    .child(
                        div()
                            .node_id(scroller)
                            .sense(Sense::SCROLL_OWNED)
                            .clip(Clip {
                                x: Overflow::Hidden,
                                y: Overflow::Scroll,
                            }),
                    )
                    .child(div()),
                cx,
            );
        });

        let node = reconciler.find_node_by_id(scroller).expect("scroller");
        assert_eq!(reconciler.scroll_candidates(), [node]);

        with_cx(|cx| reconciler.render(div().child(div()), cx));
        assert!(
            reconciler.scroll_candidates().is_empty(),
            "removed scrollers leave the next frame's candidate index"
        );
    }

    #[test]
    fn committed_region_placements_do_not_rescan_receivers() {
        use crate::view::{Component, View};

        #[derive(PartialEq)]
        struct Child;
        impl crate::view::ComponentDefinition for Child {}
        impl Component for Child {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                div()
            }
        }

        let mut reconciler = Reconciler::new();
        with_cx(|cx| reconciler.render(div().child(Child), cx));
        let target = *reconciler
            .region_placements
            .keys()
            .next()
            .expect("child output region");
        let fallbacks = reconciler.region_placement_fallbacks.get();

        assert!(reconciler.region_placement(target).is_some());
        assert_eq!(
            reconciler.region_placement_fallbacks.get(),
            fallbacks,
            "a committed region placement must not scan receiver items"
        );

        with_cx(|cx| {
            let store = crate::SignalStore::shared();
            cx.attach_signals(Rc::clone(&store));
            let nested = crate::Signal::new(&store, Id::str("region-index-nested"), || false);
            let source = nested.clone();
            reconciler.render(
                div().child(View::reactive(move |_| {
                    if source.get() {
                        div().child(div().child(Child)).child(Child)
                    } else {
                        div().child(Child)
                    }
                })),
                cx,
            );
            for value in [true, false, true] {
                nested.set(value);
                assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
                let placements = reconciler.region_placements.clone();
                reconciler.rebuild_region_placements();
                assert_eq!(
                    placements, reconciler.region_placements,
                    "partial receiver indexes must match a complete rebuild"
                );
            }
        });
    }

    fn with_cx<R>(f: impl FnOnce(&mut Cx<'_>) -> R) -> R {
        let mut store = AnimStore::new();
        let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
        f(&mut cx)
    }

    fn paragraph(node: &Node) -> &ParagraphState {
        let content = node.element.content.as_deref().expect("content").state();
        content.downcast_ref::<ParagraphState>().expect("paragraph")
    }

    fn body(node: &Node) -> String {
        paragraph(node).block().flatten().0
    }

    #[test]
    fn mounted_task_leases_survive_rebuild_but_not_removal_or_same_path_remount() {
        use crate::{Component, TaskScope, View};

        #[derive(crate::Component)]
        struct Worker {
            #[ui(root)]
            root: crate::RootAttributes,
            #[ui(key)]
            identity: crate::Identity,
            scopes: Rc<RefCell<Vec<TaskScope>>>,
            unmounted: Rc<std::cell::Cell<usize>>,
            revision: u32,
        }

        impl PartialEq for Worker {
            fn eq(&self, other: &Self) -> bool {
                self.identity == other.identity
                    && Rc::ptr_eq(&self.scopes, &other.scopes)
                    && self.revision == other.revision
            }
        }

        impl Component for Worker {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                div().key(self.revision).child(text("worker"))
            }

            fn on_mount(&self, cx: &mut Cx<'_>) {
                self.scopes.borrow_mut().push(cx.tasks());
            }

            fn on_unmount(&self, cx: &mut Cx<'_>) {
                assert!(matches!(
                    cx.tasks().spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
                self.unmounted.set(self.unmounted.get() + 1);
            }
        }

        with_cx(|cx| {
            let mut driver = crate::tasks::TaskDriver::new(|| {});
            let scopes = Rc::new(RefCell::new(Vec::new()));
            let unmounted = Rc::new(std::cell::Cell::new(0));
            let events = Rc::new(RefCell::new(Vec::new()));
            let build = |visible, revision| {
                let parent_events = Rc::clone(&events);
                let root = div().on(crate::EventKind::Click, move |event| {
                    parent_events.borrow_mut().push(event.tasks());
                });
                if visible {
                    let events = Rc::clone(&events);
                    root.child(
                        Worker {
                            root: crate::RootAttributes::new(),
                            identity: crate::Identity::new(),
                            scopes: Rc::clone(&scopes),
                            unmounted: Rc::clone(&unmounted),
                            revision,
                        }
                        .key("worker")
                        .on(crate::EventKind::Click, move |event| {
                            events.borrow_mut().push(event.tasks());
                        }),
                    )
                } else {
                    root
                }
            };
            let mut reconciler = Reconciler::new();
            reconciler.attach_tasks(driver.scope());
            reconciler.render(build(true, 0), cx);
            let old = scopes.borrow()[0].clone();
            let original = reconciler
                .node(reconciler.root().unwrap())
                .unwrap()
                .children[0];
            let event = crate::Event::PointerReleased {
                pos: crate::Point::ZERO,
                button: crate::PointerButton::Primary,
            };
            let mut context = crate::EventCtx::new(&event, original, None);
            crate::input::handlers::dispatch(&reconciler, crate::EventKind::Click, &mut context);
            let event_scope = events.borrow()[0].clone();
            let parent_scope = events.borrow()[1].clone();
            reconciler.render(build(true, 1), cx);
            assert!(reconciler.node(original).unwrap().held);
            drop(event_scope.spawn(async {}).unwrap());
            assert_eq!(scopes.borrow().len(), 1);
            let count = Rc::new(std::cell::Cell::new(0));
            let output = Rc::clone(&count);
            drop(
                old.spawn(async move {
                    output.set(1);
                })
                .unwrap(),
            );
            driver.poll(8);
            assert_eq!(count.get(), 1);
            let output = Rc::clone(&count);
            drop(
                old.spawn(async move {
                    output.set(2);
                })
                .unwrap(),
            );
            reconciler.render(build(false, 1), cx);
            assert!(!reconciler.held().is_empty());
            assert_eq!(unmounted.get(), 0);
            assert!(matches!(
                old.spawn(async {}),
                Err(crate::SpawnError::OwnerClosed)
            ));
            assert!(matches!(
                event_scope.spawn(async {}),
                Err(crate::SpawnError::OwnerClosed)
            ));
            drop(parent_scope.spawn(async {}).unwrap());
            driver.poll(8);
            assert_eq!(count.get(), 1);
            reconciler.render(build(true, 1), cx);
            assert_eq!(scopes.borrow().len(), 2);
            reconciler.advance_paint(cx);
            assert_eq!(unmounted.get(), 1);
            let live = scopes.borrow()[1].clone();
            let output = Rc::clone(&count);
            drop(
                live.spawn(async move {
                    output.set(3);
                })
                .unwrap(),
            );
            driver.poll(8);
            assert_eq!(count.get(), 3);
            assert!(matches!(
                old.spawn(async {}),
                Err(crate::SpawnError::OwnerClosed)
            ));
            drop(reconciler);
            assert!(matches!(
                live.spawn(async {}),
                Err(crate::SpawnError::OwnerClosed)
            ));
        });
    }

    #[test]
    fn inherited_paint_follows_the_current_color_without_replacing_text_layout() {
        use crate::foundation::geom::{Color, Rect};
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::draw::{DrawList, paint_reconciler_into};
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::tree::element::span;

        struct Colors(Color);
        impl StyleResolver for Colors {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                if input.element.parent().is_none() {
                    sink.ink(self.0);
                    let mut transitions = crate::render::paint::PaintTransitions::NONE;
                    transitions.set(PaintProperty::Color, AnimSpec::new(1.0, Easing::Linear));
                    sink.transitions(transitions);
                } else {
                    sink.ink(self.0);
                    let mut dependencies = crate::style::StyleDependencies::NONE;
                    let shadow_child = input.element.ancestors().count() == 2
                        && input
                            .element
                            .facts()
                            .classes
                            .contains(&crate::view::Class::str("shadow-child"));
                    if shadow_child {
                        sink.ink(Color::WHITE);
                        dependencies.set_parent(PaintProperty::Shadow, true);
                    } else {
                        dependencies.set_parent(PaintProperty::Color, true);
                    }
                    sink.dependencies(dependencies);
                    if input.element.ancestors().count() == 1 {
                        sink.border(Some((self.0, 1.0)));
                        sink.border_current_color();
                        sink.outline(Some((self.0, 2.0)));
                        sink.outline_current_color();
                        let changed = self.0.b > 0.0;
                        sink.shadows(Some(crate::render::paint::ShadowList::with_current_color(
                            [
                                (
                                    crate::tree::ShadowSpec::new(
                                        self.0,
                                        if changed { 10.0 } else { 0.0 },
                                        0.0,
                                        0.0,
                                        0.0,
                                        false,
                                    ),
                                    true,
                                ),
                                (
                                    crate::tree::ShadowSpec::new(
                                        Color::WHITE,
                                        0.0,
                                        0.0,
                                        0.0,
                                        0.0,
                                        false,
                                    ),
                                    changed,
                                ),
                            ],
                        )));
                        let mut transitions = crate::render::paint::PaintTransitions::NONE;
                        transitions.set(PaintProperty::Shadow, AnimSpec::new(1.0, Easing::Linear));
                        sink.transitions(transitions);
                    }
                }
                Rc::new(self.0)
            }
        }
        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let body = || {
            div().child(
                div()
                    .background_color(Color::WHITE)
                    .child(text("inherited").child(span("explicit").color(Color::WHITE)))
                    .child(
                        div()
                            .class("shadow-child")
                            .background_color(Color::TRANSPARENT),
                    ),
            )
        };
        let mut anims = AnimStore::new();
        let mut reconciler = Reconciler::new();
        for color in [red, blue] {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Colors(color))), None);
            if let Some(root) = reconciler.root() {
                reconciler.arena.get_mut(root).expect("root").restyle =
                    crate::style::Restyle::Match;
            }
            reconciler.render(body(), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let root = reconciler.root().expect("root");
        let card = reconciler.node(root).expect("root").children[0];
        let label = reconciler.node(card).expect("card").children[0];
        let block = paragraph(reconciler.node(label).expect("label"))
            .block()
            .clone();
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.5, 0.5, 1.0, None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        let middle = reconciler
            .node(root)
            .expect("root")
            .element
            .state
            .paint
            .current
            .color;
        assert_eq!(middle, Color::rgb(0.5, 0.0, 0.5));
        let card_paint = &reconciler.node(card).expect("card").element.state.paint;
        assert_eq!(card_paint.current.border_color, Some(middle));
        assert_eq!(card_paint.current.outline_color, Some(middle));
        assert_eq!(card_paint.current.shadows.as_slice()[0].colour, middle);
        assert_eq!(card_paint.current.shadows.as_slice()[0].dx, 5.0);
        assert_eq!(
            card_paint.current.shadows.as_slice()[1].colour,
            Color::rgb(0.75, 0.5, 0.75)
        );
        assert_eq!(card_paint.target.color, blue);
        let shadow_child = reconciler.node(card).expect("card").children[1];
        let child_paint = &reconciler
            .node(shadow_child)
            .expect("shadow child")
            .element
            .state
            .paint;
        assert_eq!(
            child_paint.current.shadows.as_slice()[0].colour,
            Color::WHITE
        );
        assert_eq!(child_paint.current.shadows.as_slice()[0].dx, 5.0);
        let label_node = reconciler.node(label).expect("label");
        assert_eq!(label_node.element.state.paint.current.color, middle);
        assert!(std::sync::Arc::ptr_eq(
            &block,
            paragraph(label_node).block()
        ));
        assert_eq!(block.runs[1].ink, Some(Color::WHITE));
        let viewport = Rect::new(0.0, 0.0, 400.0, 200.0);
        for node in reconciler.arena.iter_mut() {
            node.element.state.layout.border_box = viewport;
            node.element.state.clip.mask = viewport;
        }
        let mut list = DrawList::new(viewport);
        paint_reconciler_into(&mut list, &reconciler, viewport);
        assert_eq!(list.prims.texts[0].ink, middle);
        assert!(
            list.prims
                .rects
                .iter()
                .any(|rect| rect.border == Some((middle, 1.0)))
        );
        assert!(
            list.prims
                .rects
                .iter()
                .any(|rect| rect.border == Some((middle, 2.0)))
        );
        assert_eq!(list.prims.shadows.len(), 4);
        assert!(
            list.prims
                .shadows
                .iter()
                .any(|shadow| shadow.colour == middle)
        );
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.5, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Colors(red))), None);
            reconciler.arena.get_mut(root).expect("root").restyle = crate::style::Restyle::Match;
            reconciler.render(body(), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.75, 0.25, 1.0, None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        let card_paint = &reconciler.node(card).expect("card").element.state.paint;
        assert_eq!(
            card_paint.current.shadows.as_slice()[0].colour,
            card_paint.current.color
        );
        assert_eq!(card_paint.current.shadows.as_slice()[0].dx, 3.75);
        assert_eq!(
            card_paint.current.shadows.as_slice()[1].colour,
            Color::rgb(0.8125, 0.625, 0.8125)
        );
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 1.5, 0.75, 1.0, None);
            assert!(!reconciler.advance_paint(&mut cx));
        }
        assert_eq!(
            reconciler
                .node(card)
                .expect("card")
                .element
                .state
                .paint
                .current
                .shadows
                .as_slice()[0]
                .colour,
            red
        );
    }

    /// Declares one font size and letter spacing; the root owns the clock.
    struct Metrics {
        size: f32,
        spacing: f32,
    }

    impl crate::style::StyleResolver for Metrics {
        fn style(
            &self,
            input: crate::style::StyleInput<'_>,
            sink: &mut crate::style::StyleSink,
        ) -> Rc<dyn std::any::Any> {
            if input.element.parent().is_none() {
                sink.font_size(self.size);
                sink.letter_spacing(self.spacing);
                let mut transitions = crate::text::TextTransitions::NONE;
                let spec = crate::reactive::anim::AnimSpec::new(
                    1.0,
                    crate::reactive::anim::Easing::Linear,
                );
                transitions.set(TextProperty::Size, spec);
                transitions.set(TextProperty::LetterSpacing, spec);
                sink.text_transitions(transitions);
            }
            Rc::new(())
        }
    }

    fn render_metrics(
        reconciler: &mut Reconciler,
        anims: &mut AnimStore,
        metrics: Metrics,
        now: f64,
    ) -> bool {
        use crate::tree::element::span;

        let mut cx = Cx::new(anims, 0, 400, 200, now, 0.0, 1.0, None);
        cx.attach_style_resolver(Some(Rc::new(metrics)), None);
        if let Some(root) = reconciler.root() {
            reconciler.arena.get_mut(root).expect("root").restyle = crate::style::Restyle::Match;
        }
        reconciler.render(text("hello").child(span("fixed").font_size(30.0)), &mut cx);
        reconciler.advance_paint(&mut cx)
    }

    #[test]
    fn a_text_metric_re_measures_its_block_and_stops_when_it_lands() {
        let mut anims = AnimStore::new();
        let mut reconciler = Reconciler::new();
        render_metrics(
            &mut reconciler,
            &mut anims,
            Metrics {
                size: 10.0,
                spacing: 0.0,
            },
            0.0,
        );
        let root = reconciler.root().expect("root");
        assert_eq!(
            reconciler
                .node(root)
                .expect("root")
                .element
                .state
                .text
                .current
                .size,
            Some(10.0)
        );

        render_metrics(
            &mut reconciler,
            &mut anims,
            Metrics {
                size: 20.0,
                spacing: 2.0,
            },
            0.0,
        );
        let node = reconciler.node(root).expect("root");
        assert_eq!(node.element.state.text.target.size, Some(20.0));
        assert_eq!(
            node.element.state.text.current.size,
            Some(10.0),
            "a declaration states the target and leaves the displayed value alone"
        );
        assert_eq!(paragraph(node).block().runs[0].style.size, 10.0);
        for node in reconciler.arena.iter_mut() {
            node.element.state.layout.dirty = false;
        }

        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.25, 0.25, 1.0, None);
            assert!(
                reconciler.advance_paint(&mut cx),
                "a metric still in flight asks for another frame"
            );
        }
        let node = reconciler.node(root).expect("root");
        assert_eq!(node.element.state.text.current.size, Some(12.5));
        assert_eq!(node.element.state.text.current.letter_spacing, Some(0.5));
        let block = paragraph(node).block();
        assert_eq!(
            block.runs[0].style.size, 12.5,
            "the measured block shows the travelling value"
        );
        assert_eq!(block.runs[0].style.letter_spacing, 0.5);
        assert_eq!(
            block.runs[1].style.size, 30.0,
            "a span that states its own size keeps it"
        );
        assert!(
            node.element.state.layout.dirty,
            "a metric that moved re-measures the block"
        );

        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 1.5, 1.5, 1.0, None);
            assert!(
                !reconciler.advance_paint(&mut cx),
                "a landed metric asks for no further frame"
            );
        }
        let node = reconciler.node(root).expect("root");
        assert_eq!(node.element.state.text.current.size, Some(20.0));
        assert_eq!(paragraph(node).block().runs[0].style.size, 20.0);
    }

    /// A child that inherits a metric follows the parent's displayed value.
    struct Inherited(f32);

    impl crate::style::StyleResolver for Inherited {
        fn style(
            &self,
            input: crate::style::StyleInput<'_>,
            sink: &mut crate::style::StyleSink,
        ) -> Rc<dyn std::any::Any> {
            let inherited = input.element.parent().is_some();
            let mut dependencies = crate::style::StyleDependencies::NONE;
            dependencies.set_parent(TextProperty::Size, inherited);
            sink.dependencies(dependencies);
            sink.font_size(self.0);
            if !inherited {
                let mut transitions = crate::text::TextTransitions::NONE;
                transitions.set(
                    TextProperty::Size,
                    crate::reactive::anim::AnimSpec::new(
                        1.0,
                        crate::reactive::anim::Easing::Linear,
                    ),
                );
                sink.text_transitions(transitions);
            }
            Rc::new(())
        }
    }

    fn render_inherited(
        reconciler: &mut Reconciler,
        anims: &mut AnimStore,
        size: f32,
        now: f64,
    ) -> bool {
        let mut cx = Cx::new(anims, 0, 400, 200, now, 0.0, 1.0, None);
        cx.attach_style_resolver(Some(Rc::new(Inherited(size))), None);
        if let Some(root) = reconciler.root() {
            reconciler.arena.get_mut(root).expect("root").restyle = crate::style::Restyle::Match;
        }
        reconciler.render(div().child(div().child(text("deep"))), &mut cx);
        reconciler.advance_paint(&mut cx)
    }

    #[test]
    fn inherited_text_metrics_follow_the_parents_displayed_value() {
        let mut anims = AnimStore::new();
        let mut reconciler = Reconciler::new();
        render_inherited(&mut reconciler, &mut anims, 10.0, 0.0);
        render_inherited(&mut reconciler, &mut anims, 20.0, 0.0);
        let root = reconciler.root().expect("root");
        let wrapper = reconciler.node(root).expect("root").children[0];
        let leaf = reconciler.node(wrapper).expect("wrapper").children[0];
        assert!(
            !reconciler
                .node(leaf)
                .expect("leaf")
                .element
                .state
                .text
                .active(),
            "an inherited metric keeps no clock of its own"
        );
        assert_eq!(
            reconciler
                .node(leaf)
                .expect("leaf")
                .element
                .state
                .text
                .current
                .size,
            Some(10.0)
        );

        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.25, 0.25, 1.0, None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        for id in [wrapper, leaf] {
            let node = reconciler.node(id).expect("descendant");
            assert_eq!(node.element.state.text.target.size, Some(20.0));
            assert_eq!(
                node.element.state.text.current.size,
                Some(12.5),
                "a descendant shows the parent's travelling value, not its target"
            );
        }
        let leaf = reconciler.node(leaf).expect("leaf");
        assert_eq!(paragraph(leaf).block().runs[0].style.size, 12.5);
        assert!(leaf.element.state.layout.dirty);
    }

    #[test]
    fn inherited_transitions_override_parent_samples_then_return_to_inheritance() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::{Color, PaintTransitions};

        struct Targets(bool, bool);
        impl StyleResolver for Targets {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let child = input.element.parent().is_some();
                let inherited = child && self.0;
                let size = if self.0 {
                    20.0
                } else if child {
                    30.0
                } else {
                    10.0
                };
                let color = if self.0 {
                    Color::rgb(0.0, 1.0, 0.0)
                } else if child {
                    Color::rgb(0.0, 0.0, 1.0)
                } else {
                    Color::rgb(1.0, 0.0, 0.0)
                };
                sink.font_size(size);
                let mut dependencies = crate::style::StyleDependencies::NONE;
                dependencies.set_parent(TextProperty::Size, inherited);
                dependencies.set_parent(PaintProperty::Color, inherited);
                sink.dependencies(dependencies);
                sink.ink(color);
                let spec = AnimSpec::new(if child { 1.0 } else { 2.0 }, Easing::Linear);
                let mut text = crate::text::TextTransitions::NONE;
                text.set(TextProperty::Size, spec);
                sink.text_transitions(if self.1 {
                    text
                } else {
                    crate::text::TextTransitions::NONE
                });
                let mut paint = PaintTransitions::NONE;
                paint.set(PaintProperty::Color, spec);
                sink.transitions(if self.1 {
                    paint
                } else {
                    PaintTransitions::NONE
                });
                Rc::new(())
            }
        }

        let mut reconciler = Reconciler::new();
        let mut anims = AnimStore::new();
        for changed in [false, true] {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Targets(changed, true))), None);
            if let Some(root) = reconciler.root() {
                reconciler.arena.get_mut(root).expect("root").restyle =
                    crate::style::Restyle::Match;
            }
            reconciler.render(div().child(text("child")), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let root = reconciler.root().expect("root");
        let child = reconciler.node(root).expect("root").children[0];
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.5, 0.5, 1.0, None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        let node = reconciler.node(child).expect("child");
        assert_eq!(node.element.state.text.target.size, Some(20.0));
        assert_eq!(node.element.state.text.current.size, Some(25.0));
        assert_eq!(
            node.element.state.paint.current.color,
            Color::rgb(0.0, 0.5, 0.5)
        );
        assert_eq!(paragraph(node).block().runs[0].style.size, 25.0);
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 1.0, 0.5, 1.0, None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        let node = reconciler.node(child).expect("child");
        assert!(!node.element.state.text.active());
        assert!(!node.element.state.paint.active());
        assert_eq!(node.element.state.text.target.size, Some(20.0));
        assert_eq!(node.element.state.text.current.size, Some(15.0));
        assert_eq!(
            node.element.state.paint.current.color,
            Color::rgb(0.5, 0.5, 0.0)
        );
        assert_eq!(paragraph(node).block().runs[0].style.size, 15.0);
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 2.0, 1.0, 1.0, None);
            assert!(!reconciler.advance_paint(&mut cx));
        }
        assert_eq!(
            reconciler
                .node(child)
                .expect("child")
                .element
                .state
                .text
                .current
                .size,
            Some(20.0)
        );
        for (enabled, now) in [(true, 2.0), (true, 2.25), (false, 2.25)] {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Targets(false, enabled))), None);
            reconciler.arena.get_mut(root).expect("root").restyle = crate::style::Restyle::Match;
            reconciler.render(div().child(text("child")), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let node = reconciler.node(child).expect("child");
        assert_eq!(node.element.state.text.current.size, Some(30.0));
        assert!(!node.element.state.text.active());
        assert_eq!(
            node.element.state.paint.current.color,
            crate::Color::rgb(0.0, 0.0, 1.0)
        );
        assert!(!node.element.state.paint.active());
    }

    #[test]
    fn decoration_origins_sample_independently_without_changing_glyph_layout() {
        use crate::foundation::geom::{Color, Rect};
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::draw::{DrawList, paint_reconciler_into};
        use crate::style::{DecorationPropagation, StyleInput, StyleResolver, StyleSink};
        use crate::text::{DecorationLines, TextDecoration, TextDecorationStyle, TextStyle};

        struct Origins(bool);
        impl StyleResolver for Origins {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let depth = input.element.ancestors().count();
                let size = match (self.0, depth) {
                    (_, 2) => 8.0,
                    (false, _) => 10.0,
                    (true, 0) => 20.0,
                    (true, _) => 50.0,
                };
                let color = match (self.0, depth) {
                    (_, 2) => Color::WHITE,
                    (false, _) => Color::rgb(1.0, 0.0, 0.0),
                    (true, 0) => Color::rgb(0.0, 0.0, 1.0),
                    (true, _) => Color::rgb(0.0, 1.0, 0.0),
                };
                sink.ink(color);
                sink.font_size(size);
                sink.decoration_propagation(DecorationPropagation {
                    inherit_parent: true,
                    own: (depth < 2).then(|| TextDecoration {
                        lines: DecorationLines::UNDERLINE,
                        style: TextDecorationStyle::Solid,
                        font: TextStyle::new(size),
                        color,
                    }),
                });
                if depth < 2 {
                    let duration = if depth == 0 { 2.0 } else { 4.0 };
                    let spec = AnimSpec::new(duration, Easing::Linear);
                    let mut paint = crate::PaintTransitions::NONE;
                    paint.set(PaintProperty::Color, spec);
                    sink.transitions(paint);
                    let mut text = crate::text::TextTransitions::NONE;
                    text.set(TextProperty::Size, spec);
                    sink.text_transitions(text);
                }
                Rc::new(())
            }
        }

        let mut reconciler = Reconciler::new();
        let mut anims = AnimStore::new();
        for changed in [false, true] {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Origins(changed))), None);
            if let Some(root) = reconciler.root() {
                reconciler.arena.get_mut(root).expect("root").restyle =
                    crate::style::Restyle::Match;
            }
            reconciler.render(div().child(div().child(text("fixed glyphs"))), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let root = reconciler.root().expect("root");
        let inner = reconciler.node(root).expect("root").children[0];
        let leaf = reconciler.node(inner).expect("inner").children[0];
        let block = paragraph(reconciler.node(leaf).expect("leaf"))
            .block()
            .clone();
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.5, 0.5, 1.0, None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        let samples = reconciler
            .node(leaf)
            .expect("leaf")
            .element
            .state
            .decorations
            .samples
            .clone();
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].font.size, 12.5);
        assert_eq!(samples[0].color, Color::rgb(0.75, 0.0, 0.25));
        assert_eq!(samples[1].font.size, 15.0);
        assert_eq!(samples[1].color, Color::rgb(0.875, 0.125, 0.0));
        assert!(block.decorations.is_empty());
        assert_eq!(block.runs[0].style.size, 8.0);
        assert!(std::sync::Arc::ptr_eq(
            &block,
            paragraph(reconciler.node(leaf).expect("leaf")).block()
        ));
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.5, 0.0, 1.0, None);
            reconciler.advance_paint(&mut cx);
        }
        assert!(std::sync::Arc::ptr_eq(
            &samples,
            &reconciler
                .node(leaf)
                .expect("leaf")
                .element
                .state
                .decorations
                .samples
        ));
        let viewport = Rect::new(0.0, 0.0, 400.0, 200.0);
        for node in reconciler.arena.iter_mut() {
            node.element.state.layout.border_box = viewport;
            node.element.state.clip.mask = viewport;
        }
        let mut list = DrawList::new(viewport);
        paint_reconciler_into(&mut list, &reconciler, viewport);
        assert_eq!(list.prims.texts[0].decorations, samples);
        let mut changed = list.prims.texts[0].clone();
        changed.decorations = Default::default();
        assert!(!changed.same_as(&list.prims.texts[0]));
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.5, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Origins(false))), None);
            reconciler.arena.get_mut(root).expect("root").restyle = crate::style::Restyle::Match;
            reconciler.render(div().child(div().child(text("fixed glyphs"))), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        assert_eq!(
            reconciler
                .node(leaf)
                .expect("leaf")
                .element
                .state
                .decorations
                .samples,
            samples
        );
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.625, 0.125, 1.0, None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        let after = &reconciler
            .node(leaf)
            .expect("leaf")
            .element
            .state
            .decorations
            .samples;
        assert_eq!(after[0].font.size, 11.875);
        assert_eq!(after[1].font.size, 13.75);
        assert!(std::sync::Arc::ptr_eq(
            &block,
            paragraph(reconciler.node(leaf).expect("leaf")).block()
        ));
    }

    #[test]
    fn inline_holder_boundaries_recascade_without_measurement_and_survive_retirement() {
        use crate::style::{
            DecorationPropagation, StyleDependencies, StyleInput, StyleResolver, StyleSink,
        };
        use crate::text::{
            AtomBox, DecorationLines, TextDecoration, TextDecorationStyle, TextStyle,
        };
        use crate::view::{Class, TransitionClasses};

        struct Origins {
            snapshot: Rc<()>,
        }
        impl StyleResolver for Origins {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                sink.font_size(20.0);
                sink.ink(crate::Color::rgb(1.0, 0.0, 0.0));
                let mut dependencies = StyleDependencies::NONE;
                dependencies.set_parent(TextProperty::Size, input.element.parent().is_some());
                dependencies.set_parent(PaintProperty::Color, input.element.parent().is_some());
                sink.dependencies(dependencies);
                let depth = input.element.ancestors().count();
                if depth > 0 {
                    sink.font_size(5.0);
                    sink.ink(crate::Color::WHITE);
                }
                sink.decoration_propagation(DecorationPropagation {
                    inherit_parent: true,
                    own: (depth < 2).then(|| TextDecoration {
                        lines: if depth == 0 {
                            DecorationLines::UNDERLINE
                        } else {
                            DecorationLines::LINE_THROUGH
                        },
                        style: TextDecorationStyle::Solid,
                        font: TextStyle::new(20.0),
                        color: crate::Color::BLACK,
                    }),
                });
                if input.element.has_class(Class::str("item-leave-to")) {
                    assert!(input.formatting.atomic_inline);
                    sink.opacity(0.0);
                    let mut transitions = crate::PaintTransitions::NONE;
                    transitions.set(
                        PaintProperty::Opacity,
                        crate::AnimSpec::new(1.0, crate::Easing::Linear),
                    );
                    sink.transitions(transitions);
                }
                self.snapshot.clone()
            }
        }

        let build = |holder: Option<Id>, unrelated: Option<Id>, visible: bool| {
            let mut root = text("outer \u{fffc}");
            for route in holder.into_iter().chain(unrelated) {
                root = root.atom(AtomBox::new(6, crate::Size::ZERO).holder(route));
            }
            if visible {
                root = root.child(
                    div()
                        .key(Id::str("item"))
                        .transition_classes(TransitionClasses::named("item"))
                        .child(text("inside")),
                );
            }
            root
        };
        let mut anims = AnimStore::new();
        let mut bootstrap = Reconciler::new();
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 0.0, 0.0, 1.0, None);
            bootstrap.render(build(None, None, true), &mut cx);
        }
        let root = bootstrap.root().expect("root");
        let holder = bootstrap.node(root).expect("root").children[0];
        let leaf = bootstrap.node(holder).expect("holder").children[0];
        let holder_route = bootstrap.node(holder).expect("holder").route;
        let leaf_route = bootstrap.node(leaf).expect("leaf").route;
        let resolver = Rc::new(Origins {
            snapshot: Rc::new(()),
        });
        let mut reconciler = Reconciler::new();
        let mut outgoing = None;
        for (atomic, visible, now) in [
            (true, true, 0.0),
            (false, true, 0.1),
            (true, true, 0.2),
            (false, false, 0.2),
            (false, false, 0.3),
            (false, true, 0.4),
        ] {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(resolver.clone()), None);
            reconciler.render(
                build(atomic.then_some(holder_route), Some(leaf_route), visible),
                &mut cx,
            );
            reconciler.advance_paint(&mut cx);
            let root = reconciler.root().expect("root");
            if visible {
                let holder = reconciler.node(root).expect("root").children[0];
                let leaf = reconciler.node(holder).expect("holder").children[0];
                let node = reconciler.node(holder).expect("holder");
                assert_eq!(node.formatting.atomic_inline, atomic);
                assert_eq!(
                    node.style_record
                        .as_ref()
                        .expect("record")
                        .formatting
                        .atomic_inline,
                    atomic
                );
                assert_eq!(node.element.state.text.current.size, Some(20.0));
                assert_eq!(
                    node.element.state.paint.current.color,
                    crate::Color::rgb(1.0, 0.0, 0.0)
                );
                let leaf = reconciler.node(leaf).expect("leaf");
                assert!(!leaf.formatting.atomic_inline);
                assert!(
                    leaf.element
                        .content
                        .as_ref()
                        .expect("content")
                        .inline_layout()
                        .is_none()
                );
                let samples = &leaf.element.state.decorations.samples;
                assert_eq!(samples.len(), if atomic { 1 } else { 2 });
                assert_eq!(
                    samples.last().expect("own").lines,
                    DecorationLines::LINE_THROUGH
                );
                if now < 0.3 {
                    outgoing = Some(holder);
                }
            }
            if now >= 0.3 {
                let held = reconciler.node(outgoing.expect("outgoing")).expect("held");
                assert!(held.held);
                assert!(held.formatting.atomic_inline);
                let leaf = reconciler.node(held.children[0]).expect("held leaf");
                assert_eq!(leaf.element.state.decorations.samples.len(), 1);
                assert_eq!(
                    leaf.element.state.decorations.bindings[0].origin,
                    crate::style::DecorationOrigin::Live(held.id)
                );
            }
        }
        let mut cx = Cx::new(&mut anims, 0, 400, 200, 2.0, 0.0, 1.0, None);
        cx.attach_style_resolver(Some(resolver), None);
        reconciler.advance_paint(&mut cx);
        assert!(reconciler.node(outgoing.expect("outgoing")).is_none());
    }

    #[test]
    fn held_inheritance_freezes_external_samples_and_preserves_internal_clocks() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::style::{StyleDependencies, StyleInput, StyleResolver, StyleSink};
        use crate::view::{Class, TransitionClasses};

        struct Values(f32);
        impl StyleResolver for Values {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let inherited = input.element.parent().is_some();
                sink.font_size(self.0);
                sink.decoration_propagation(crate::style::DecorationPropagation {
                    inherit_parent: true,
                    own: (input.element.ancestors().count() < 2).then(|| {
                        crate::text::TextDecoration {
                            lines: crate::text::DecorationLines::UNDERLINE,
                            style: crate::text::TextDecorationStyle::Solid,
                            font: crate::text::TextStyle::new(self.0),
                            color: crate::Color::BLACK,
                        }
                    }),
                });
                sink.font_weight(crate::Weight(400));
                let mut dependencies = StyleDependencies::NONE;
                dependencies.set_parent(TextProperty::Size, inherited);
                sink.dependencies(dependencies);
                if !inherited {
                    let mut transitions = crate::text::TextTransitions::NONE;
                    transitions.set(TextProperty::Size, AnimSpec::new(2.0, Easing::Linear));
                    sink.text_transitions(transitions);
                }
                if input.element.has_class(Class::str("item-leave-to")) {
                    sink.font_weight(crate::Weight(800));
                    let mut text = crate::text::TextTransitions::NONE;
                    text.set(TextProperty::Weight, AnimSpec::new(2.0, Easing::Linear));
                    sink.text_transitions(text);
                    sink.opacity(0.0);
                    let mut transitions = crate::PaintTransitions::NONE;
                    transitions.set(PaintProperty::Opacity, AnimSpec::new(2.0, Easing::Linear));
                    sink.transitions(transitions);
                }
                Rc::new(())
            }
        }

        let build = |visible: bool| {
            let root = div();
            if visible {
                root.child(
                    div()
                        .key(Id::str("item"))
                        .transition_classes(TransitionClasses::named("item"))
                        .child(text("outgoing")),
                )
            } else {
                root
            }
        };
        let mut reconciler = Reconciler::new();
        let mut anims = AnimStore::new();
        let mut outgoing = None;
        for (size, visible, now) in [
            (10.0, true, 0.0),
            (20.0, true, 0.0),
            (20.0, true, 0.5),
            (20.0, false, 0.5),
            (20.0, false, 1.0),
        ] {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Values(size))), None);
            if let Some(root) = reconciler.root() {
                reconciler.arena.get_mut(root).expect("root").restyle =
                    crate::style::Restyle::Match;
            }
            reconciler.render(build(visible), &mut cx);
            reconciler.advance_paint(&mut cx);
            if visible {
                let root = reconciler.root().expect("root");
                outgoing = Some(reconciler.node(root).expect("root").children[0]);
            }
        }
        let outgoing = outgoing.expect("outgoing");
        let node = reconciler.node(outgoing).expect("held generation");
        let leaf = node.children[0];
        assert!(node.held);
        assert_eq!(node.element.state.text.target.size, Some(20.0));
        assert_eq!(node.element.state.text.current.size, Some(12.5));
        let samples = &reconciler
            .node(leaf)
            .expect("leaf")
            .element
            .state
            .decorations
            .samples;
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].font.size, 12.5);
        assert_eq!(samples[1].font.size, 12.5);
        assert_eq!(samples[0].font.weight, crate::Weight(400));
        assert_eq!(samples[1].font.weight, crate::Weight(400));
        let bindings = &reconciler
            .node(leaf)
            .expect("leaf")
            .element
            .state
            .decorations
            .bindings;
        assert_eq!(bindings[0].origin, crate::style::DecorationOrigin::Frozen);
        assert_eq!(
            bindings[1].origin,
            crate::style::DecorationOrigin::Live(outgoing)
        );
        assert_eq!(
            paragraph(reconciler.node(leaf).expect("leaf")).block().runs[0]
                .style
                .size,
            12.5
        );
        let root = reconciler.root().expect("live root");
        assert_eq!(
            reconciler
                .node(root)
                .expect("root")
                .element
                .state
                .text
                .current
                .size,
            Some(15.0)
        );
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 1.25, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Values(20.0))), None);
            reconciler.render(build(true), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let incoming = reconciler.node(root).expect("root").children[0];
        assert_ne!(incoming, outgoing);
        let outgoing_samples = &reconciler
            .node(leaf)
            .expect("outgoing leaf")
            .element
            .state
            .decorations
            .samples;
        assert_eq!(outgoing_samples[0].font.size, 12.5);
        assert_eq!(outgoing_samples[1].font.weight, crate::Weight(450));
        let incoming_leaf = reconciler.node(incoming).expect("incoming").children[0];
        let incoming_samples = &reconciler
            .node(incoming_leaf)
            .expect("incoming leaf")
            .element
            .state
            .decorations
            .samples;
        assert_eq!(incoming_samples[0].font.size, 16.25);
        assert_eq!(incoming_samples[1].font.size, 16.25);
        assert_eq!(
            reconciler
                .node(outgoing)
                .expect("held")
                .element
                .state
                .text
                .current
                .size,
            Some(12.5)
        );
        assert!(
            reconciler
                .node(outgoing)
                .expect("held")
                .element
                .state
                .paint
                .active()
        );
        {
            let mut cx = Cx::new(&mut anims, 0, 400, 200, 3.1, 0.0, 1.0, None);
            reconciler.advance_paint(&mut cx);
        }
        assert!(reconciler.node(outgoing).is_none());
        assert!(reconciler.node(leaf).is_none());
        assert!(reconciler.node(incoming).is_some());
    }

    struct Column {
        text: &'static str,
    }

    test_declaration!(Column);
    impl Column {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().declare(cx, tree);
            let child = text(self.text).declare(cx, tree);
            tree.child(root, child);
            root
        }
    }

    struct ChildrenHost {
        children: Children,
    }

    test_declaration!(ChildrenHost);
    impl ChildrenHost {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            div().child(self.children).declare(cx, tree)
        }
    }

    struct KeyedText {
        key: Id,
        body: &'static str,
    }

    test_declaration!(KeyedText, KeyedText::key, |_| None);
    impl KeyedText {
        fn key(&self) -> Option<Id> {
            Some(self.key)
        }

        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            text(self.body).declare(cx, tree)
        }
    }

    struct KeyedHost {
        first: Option<Id>,
        second: Option<Id>,
        reversed: bool,
    }

    test_declaration!(KeyedHost);
    impl KeyedHost {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().declare(cx, tree);
            let first = self
                .first
                .map(|key| KeyedText { key, body: "a" }.build(cx, tree));
            let second = self
                .second
                .map(|key| KeyedText { key, body: "b" }.build(cx, tree));
            if self.reversed {
                tree.children(root, [second, first].into_iter().flatten());
            } else {
                tree.children(root, [first, second].into_iter().flatten());
            }
            root
        }
    }

    /// Changes the leaf's template type while keeping its key.
    struct LeafRow {
        key: Id,
    }

    test_declaration!(LeafRow, LeafRow::key, |_| None);
    impl LeafRow {
        fn key(&self) -> Option<Id> {
            Some(self.key)
        }

        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            div().row().declare(cx, tree)
        }
    }

    struct TypeSwitch {
        second: bool,
    }

    test_declaration!(TypeSwitch);
    impl TypeSwitch {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().declare(cx, tree);
            let key = Id::str("leaf");
            let child = if self.second {
                LeafRow { key }.build(cx, tree)
            } else {
                KeyedText { key, body: "text" }.build(cx, tree)
            };
            tree.child(root, child);
            root
        }
    }

    struct ScopeProbe {
        key: Id,
        seen: Rc<RefCell<Vec<Id>>>,
    }

    test_declaration!(ScopeProbe, ScopeProbe::key, |_| None);
    impl ScopeProbe {
        fn key(&self) -> Option<Id> {
            Some(self.key)
        }

        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            self.seen.borrow_mut().push(cx.scope());
            div().declare(cx, tree)
        }
    }

    fn probes(seen: &Rc<RefCell<Vec<Id>>>, reversed: bool) -> ChildrenHost {
        let a = ScopeProbe {
            key: Id::str("a"),
            seen: Rc::clone(seen),
        };
        let b = ScopeProbe {
            key: Id::str("b"),
            seen: Rc::clone(seen),
        };
        let mut children = Children::default();
        if reversed {
            children.push(b);
            children.push(a);
        } else {
            children.push(a);
            children.push(b);
        }
        ChildrenHost { children }
    }

    #[test]
    fn a_template_mounts_once_and_updates_its_data() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let stats = reconciler.render_with_stats(Column { text: "a" }, cx);
            assert_eq!(stats.mounted, 2);
            let root = reconciler.root().expect("root");
            let child = reconciler.node(root).expect("node").children[0];
            assert_eq!(body(reconciler.node(child).expect("child")), "a");

            let stats = reconciler.render_with_stats(Column { text: "b" }, cx);
            assert_eq!(reconciler.root(), Some(root));
            assert_eq!(reconciler.node(root).expect("node").children[0], child);
            assert_eq!(body(reconciler.node(child).expect("child")), "b");
            assert_eq!(stats.mounted, 0);
            assert!(stats.updated >= 1);
        });
    }

    #[test]
    fn state_survives_prop_updates_and_resets_on_remount() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(Column { text: "a" }, cx);
            let root = reconciler.root().expect("root");
            let rect = crate::foundation::geom::Rect::new(1.0, 2.0, 3.0, 4.0);
            reconciler
                .node_mut(root)
                .expect("node")
                .element
                .state
                .layout
                .border_box = rect;

            reconciler.render_with_stats(Column { text: "b" }, cx);
            assert_eq!(reconciler.root(), Some(root));
            assert_eq!(
                reconciler
                    .node(root)
                    .expect("node")
                    .element
                    .state
                    .layout
                    .border_box,
                rect
            );

            let stats = reconciler.render_with_stats(text("x"), cx);
            let new = reconciler.root().expect("new root");
            assert_ne!(new, root);
            assert_eq!(
                reconciler
                    .node(new)
                    .expect("node")
                    .element
                    .state
                    .layout
                    .border_box,
                crate::foundation::geom::Rect::ZERO
            );
            assert_eq!(stats.retired, 1);
        });
    }

    #[test]
    fn a_keyed_child_keeps_identity_across_reorder() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let a = Id::str("a");
            let b = Id::str("b");
            reconciler.render_with_stats(
                KeyedHost {
                    first: Some(a),
                    second: Some(b),
                    reversed: false,
                },
                cx,
            );
            let root = reconciler.root().expect("root");
            let children = reconciler.node(root).expect("node").children.clone();
            assert_eq!(children.len(), 2);
            let (a_id, b_id) = (children[0], children[1]);
            let a_route = reconciler.node(a_id).expect("a").route;
            let b_route = reconciler.node(b_id).expect("b").route;

            reconciler.render_with_stats(
                KeyedHost {
                    first: Some(a),
                    second: Some(b),
                    reversed: true,
                },
                cx,
            );
            let reversed = reconciler.node(root).expect("node").children.clone();
            assert_eq!(reversed.as_slice(), &[b_id, a_id]);
            assert_eq!(reconciler.node(a_id).expect("a").route, a_route);
            assert_eq!(reconciler.node(b_id).expect("b").route, b_route);
        });
    }

    #[test]
    fn queued_focus_follows_the_captured_mount_and_never_its_replacement() {
        use crate::tree::reference::ElementRef;

        with_cx(|cx| {
            let target = ElementRef::new();
            let mut reconciler = Reconciler::new();
            let input = |key| div().key(key).bind(&target);
            reconciler.render(input("original"), cx);
            let original = reconciler.resolve(&target).expect("original mount");
            reconciler.request_focus(&target);
            reconciler.render(input("original"), cx);
            assert_eq!(reconciler.take_focus_requests(), vec![original]);

            reconciler.request_focus(&target);
            reconciler.render(input("replacement"), cx);
            let replacement = reconciler.resolve(&target).expect("replacement mount");
            assert_ne!(replacement, original);
            assert!(
                reconciler.take_focus_requests().is_empty(),
                "a request made before commit must not follow a rebound reference"
            );
            reconciler.request_focus(&target);
            assert_eq!(reconciler.take_focus_requests(), vec![replacement]);
        });
    }

    #[test]
    fn element_references_follow_live_mounts_not_routes_or_paint_lifetimes() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::task::{Context, Poll, Wake, Waker};

        use crate::tree::reference::{ElementRef, TargetError};

        with_cx(|cx| {
            use crate::tree::attributes::ParentElement;
            use crate::view::{Callback, Popup, PopupDismissReason};
            let anchor = ElementRef::new();
            let popup_root = ElementRef::new();
            let notices = Rc::new(std::cell::Cell::new(0));
            let mut reconciler = Reconciler::new();
            let driver = crate::tasks::TaskDriver::new(|| {});
            reconciler.attach_tasks(driver.scope());
            let page = |anchor_key, popup_key, reversed| {
                let popup = Popup::new(&anchor)
                    .key(popup_key)
                    .bind(&popup_root)
                    .on_dismiss(Callback::new({
                        let notices = notices.clone();
                        move |reason| {
                            assert_eq!(reason, PopupDismissReason::AnchorUnavailable);
                            notices.set(notices.get() + 1);
                        }
                    }))
                    .child(div().sense(crate::Sense::FOCUSABLE));
                let anchor = div().key(anchor_key).bind(&anchor);
                if reversed {
                    div().child(popup).child(anchor)
                } else {
                    div().child(anchor).child(popup)
                }
            };
            reconciler.render(page("original", "popup", false), cx);
            let path = *reconciler.popups.keys().next().unwrap();
            let region = reconciler.popups[&path].region;
            let root = reconciler.resolve(&popup_root).unwrap();
            let original = reconciler.resolve(&anchor).unwrap();
            let captured = reconciler.popups[&path].captured.as_ref().unwrap();
            assert_eq!(reconciler.resolve_target(captured), Ok(original));
            reconciler.render(page("original", "popup", true), cx);
            assert_eq!(reconciler.popups[&path].region, region);
            assert_eq!(reconciler.resolve(&popup_root), Ok(root));
            assert!(reconciler.popups[&path].available);
            assert_eq!(reconciler.node(root).unwrap().parent, reconciler.root());
            reconciler
                .node_mut(original)
                .unwrap()
                .element
                .state
                .layout
                .has_box = true;
            reconciler.refresh_popup_anchors();
            reconciler.notify_unavailable_popups();
            assert_eq!(notices.get(), 0);
            let popup_tasks = reconciler.tasks_for(root);
            reconciler.render(page("replacement", "popup", false), cx);
            assert_ne!(reconciler.resolve(&anchor), Ok(original));
            assert!(!reconciler.popups[&path].available);
            let child = reconciler.node(root).unwrap().children[0];
            assert!(!reconciler.popup_allows(child));
            reconciler.refresh_popup_anchors();
            reconciler.refresh_popup_anchors();
            reconciler.notify_unavailable_popups();
            reconciler.notify_unavailable_popups();
            assert_eq!(notices.get(), 1);
            assert!(matches!(
                popup_tasks.spawn(async {}),
                Err(crate::SpawnError::OwnerClosed)
            ));
            reconciler.render(page("replacement", "popup", true), cx);
            assert!(!reconciler.popups[&path].available);
            let anchor_id = reconciler.resolve(&anchor).unwrap();
            reconciler
                .node_mut(anchor_id)
                .unwrap()
                .element
                .state
                .layout
                .has_box = true;
            reconciler.render(page("replacement", "new-popup", true), cx);
            reconciler.refresh_popup_anchors();
            reconciler.notify_unavailable_popups();
            let activation = reconciler.popups.values().next().unwrap();
            assert!(activation.available);
            assert_ne!(activation.region, region);
            let new_region = activation.region;
            assert_eq!(notices.get(), 1);
            let count = reconciler.popups.len();
            reconciler.render(
                crate::view::FocusScope::new()
                    .child(Popup::new(Point::new(20.0, 30.0)).key("rejected")),
                cx,
            );
            assert_eq!(reconciler.popups.len(), count);
            assert_eq!(
                reconciler.popups.values().next().unwrap().region,
                new_region
            );
            reconciler.render(div(), cx);
            reconciler.refresh_popup_anchors();
            reconciler.notify_unavailable_popups();
            assert!(reconciler.popups.is_empty());
            assert_eq!(notices.get(), 1);

            let descendant_notices = Rc::new(std::cell::Cell::new(0));
            reconciler.render(
                div().child(
                    Popup::new(Point::new(10.0, 10.0))
                        .key("invalid-parent")
                        .gap(f32::NAN)
                        .on_dismiss(Callback::new({
                            let notices = notices.clone();
                            move |_| notices.set(notices.get() + 1)
                        }))
                        .child(
                            Popup::new(Point::new(20.0, 20.0)).on_dismiss(Callback::new({
                                let notices = descendant_notices.clone();
                                move |_| notices.set(notices.get() + 1)
                            })),
                        ),
                ),
                cx,
            );
            reconciler.refresh_popup_anchors();
            assert!(reconciler.popups.values().all(|popup| !popup.available));
            reconciler.notify_unavailable_popups();
            assert_eq!(notices.get(), 2);
            assert_eq!(descendant_notices.get(), 0);
            reconciler.render(div(), cx);
            let left = ElementRef::new();
            let right = ElementRef::new();
            reconciler.render(
                div()
                    .child(Popup::new(&right).bind(&left).key("left"))
                    .child(Popup::new(&left).bind(&right).key("right")),
                cx,
            );
            assert!(reconciler.popups.values().all(|popup| !popup.available));
        });

        #[derive(Default)]
        struct WakeCount(AtomicUsize);

        impl Wake for WakeCount {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        with_cx(|cx| {
            let reference = ElementRef::new();
            let child = ElementRef::new();
            let mut reconciler = Reconciler::new();
            assert_eq!(reconciler.resolve(&reference), Err(TargetError::Unbound));
            reconciler.render(
                div()
                    .key(Id::str("old"))
                    .bind(&reference)
                    .child(div().bind(&child)),
                cx,
            );
            let original = reconciler.resolve(&reference).unwrap();
            let original_child = reconciler.resolve(&child).unwrap();
            let pending = reference.capture(&reconciler.runtime);
            let mounted = reconciler.capture_target(&reference).unwrap();
            assert_eq!(reconciler.resolve_target(&mounted), Ok(original));
            assert_eq!(
                reconciler.resolve(&reference),
                reconciler.root().ok_or(TargetError::Unbound)
            );
            let mut other = Reconciler::new();
            assert_eq!(other.resolve(&reference), Err(TargetError::WrongRuntime));

            reconciler.render(div().key(Id::str("new")), cx);
            assert!(reconciler.node(original).unwrap().held);
            assert!(reconciler.node(original_child).is_some());
            assert_eq!(
                (reconciler.resolve(&reference), reconciler.resolve(&child)),
                (Err(TargetError::Unbound), Err(TargetError::Unbound)),
                "leaving pixels and their descendants are not live bindings"
            );

            reconciler.render(div().key(Id::str("new")).bind(&reference), cx);
            let replacement = reconciler.resolve(&reference).unwrap();
            assert_ne!(replacement, original);
            assert_eq!(
                reconciler.resolve_target(&mounted),
                Err(TargetError::Removed)
            );
            assert_eq!(
                pending.resolve(&reconciler.runtime),
                Err(TargetError::Removed),
                "a submitted operation cannot retarget the replacement mount"
            );
            reconciler.render(div().key(Id::str("new")).bind(&reference), cx);
            assert_eq!(reconciler.resolve(&reference), Ok(replacement));
            other.render(div().bind(&reference), cx);
            assert_eq!(
                reconciler.resolve(&reference),
                Err(TargetError::DuplicateBinding)
            );
            drop(other);
            assert_eq!(reconciler.resolve(&reference), Ok(replacement));
            drop(reconciler);
            let fresh = Reconciler::new();
            assert_eq!(fresh.resolve(&reference), Err(TargetError::Unbound));

            let deferred = ElementRef::new();
            let mut fresh = fresh;
            let pending = deferred.capture(&fresh.runtime);
            assert!(matches!(
                fresh.capture_target(&deferred),
                Err(TargetError::Unbound)
            ));
            fresh.render(div().bind(&deferred), cx);
            assert_eq!(pending.resolve(&fresh.runtime), fresh.resolve(&deferred));
            let wake_count = Arc::new(WakeCount::default());
            let waker = Waker::from(Arc::clone(&wake_count));
            let mut context = Context::from_waker(&waker);
            let mut accepted = fresh.scroll_to(&deferred, Default::default());
            assert_eq!(Pin::new(&mut accepted).poll(&mut context), Poll::Pending);
            let operation = fresh.take_scroll_operations().pop().unwrap();
            operation.complete(Ok(crate::input::scroll::ScrollOutcome::Unchanged));
            assert_eq!(wake_count.0.load(Ordering::Relaxed), 1);
            assert_eq!(
                Pin::new(&mut accepted).poll(&mut context),
                Poll::Ready(Ok(crate::input::scroll::ScrollOutcome::Unchanged))
            );
            let mut request = fresh.scroll_to(&deferred, Default::default());
            assert!(request.try_result().is_none());
            assert_eq!(Pin::new(&mut request).poll(&mut context), Poll::Pending);
            let mut read = fresh.read_clipboard_text();
            assert_eq!(Pin::new(&mut read).poll(&mut context), Poll::Pending);
            let operation = fresh.take_clipboard_reads().pop().unwrap();
            operation.complete(Ok(Some(String::new())));
            assert_eq!(wake_count.0.load(Ordering::Relaxed), 2);
            assert_eq!(
                Pin::new(&mut read).poll(&mut context),
                Poll::Ready(Ok(Some(String::new())))
            );
            assert!(read.try_take_result().is_none());
            let mut pending_read = fresh.read_clipboard_text();
            assert_eq!(
                Pin::new(&mut pending_read).poll(&mut context),
                Poll::Pending
            );
            drop(fresh);
            assert_eq!(wake_count.0.load(Ordering::Relaxed), 4);
            assert_eq!(
                pending_read.try_take_result(),
                Some(Err(
                    crate::input::clipboard::ClipboardReadError::RuntimeClosed
                ))
            );
            assert_eq!(
                request.try_result(),
                Some(Err(crate::input::scroll::ScrollError::RuntimeClosed))
            );
        });
    }

    #[test]
    fn popup_task_generations_change_only_with_committed_activations() {
        use std::cell::Cell;

        use crate::{Component, ElementRef, FocusScope, Popup, Signal, TaskScope, View};

        #[derive(PartialEq, crate::Component)]
        struct Rootless {
            #[ui(root)]
            root: crate::RootAttributes,
            #[ui(children)]
            inputs: crate::ComponentInputs,
        }

        impl Component for Rootless {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                FocusScope::new().child(cx.children())
            }
        }

        #[derive(Default)]
        struct Leases {
            builds: RefCell<Vec<TaskScope>>,
            events: RefCell<Vec<(bool, bool)>>,
            mounts: Cell<usize>,
            initializations: Cell<usize>,
            polled: Cell<usize>,
            root: ElementRef,
        }

        struct Worker(Rc<Leases>);

        impl PartialEq for Worker {
            fn eq(&self, other: &Self) -> bool {
                Rc::ptr_eq(&self.0, &other.0)
            }
        }

        impl crate::ComponentDefinition for Worker {}
        impl Component for Worker {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let state = cx.state("persistent", || {
                    self.0.initializations.set(self.0.initializations.get() + 1);
                    42
                });
                assert_eq!(state.get(), 42);
                let tasks = cx.tasks();
                self.0.builds.borrow_mut().push(tasks.clone());
                let output = self.0.clone();
                assert!(
                    tasks
                        .spawn(async move {
                            output.polled.set(output.polled.get() + 1);
                        })
                        .is_ok()
                );
                let leases = self.0.clone();
                div()
                    .bind(&self.0.root)
                    .on(crate::EventKind::Click, move |event| {
                        leases.events.borrow_mut().push((
                            tasks.spawn(async {}).is_ok(),
                            event.tasks().spawn(async {}).is_ok(),
                        ));
                    })
            }

            fn on_mount(&self, _: &mut Cx<'_>) {
                self.0.mounts.set(self.0.mounts.get() + 1);
            }
        }

        struct Host {
            anchor: Signal<Point>,
            rejected: Signal<bool>,
            revision: Signal<u32>,
            leases: Rc<Leases>,
            sibling: Rc<Leases>,
            popup: ElementRef,
        }

        impl PartialEq for Host {
            fn eq(&self, other: &Self) -> bool {
                self.anchor == other.anchor
                    && self.rejected == other.rejected
                    && self.revision == other.revision
                    && Rc::ptr_eq(&self.leases, &other.leases)
                    && Rc::ptr_eq(&self.sibling, &other.sibling)
                    && self.popup == other.popup
            }
        }

        impl crate::ComponentDefinition for Host {}
        impl Component for Host {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                let _ = self.revision.get();
                let group = Rootless {
                    root: crate::RootAttributes::new(),
                    inputs: crate::ComponentInputs::new(),
                }
                .child(
                    Popup::new(self.anchor.get())
                        .bind(&self.popup)
                        .child(Popup::new(Point::new(5.0, 5.0)).child(Worker(self.leases.clone()))),
                );
                let group = if self.rejected.get() {
                    group.class("requires-an-element-root")
                } else {
                    group
                };
                div().child(group).child(Worker(self.sibling.clone()))
            }
        }

        for dirty in [false, true] {
            with_cx(|cx| {
                let store = crate::SignalStore::shared();
                cx.attach_signals(store.clone());
                let anchor = Signal::new(&store, Id::str("anchor"), || Point::new(10.0, 10.0));
                let rejected = Signal::new(&store, Id::str("rejected"), || false);
                let revision = Signal::new(&store, Id::str("revision"), || 0);
                let leases = Rc::new(Leases::default());
                let sibling = Rc::new(Leases::default());
                let popup = ElementRef::new();
                let host = || Host {
                    anchor: anchor.clone(),
                    rejected: rejected.clone(),
                    revision: revision.clone(),
                    leases: leases.clone(),
                    sibling: sibling.clone(),
                    popup: popup.clone(),
                };
                let rebuild = |tree: &mut Reconciler, cx: &mut Cx<'_>, accepted| {
                    revision.update(|value| *value += 1);
                    if dirty {
                        assert_eq!(
                            tree.rebuild_pending_scopes(cx),
                            if accepted {
                                BuildOutcome::Rebuilt
                            } else {
                                BuildOutcome::NeedsFullBuild
                            }
                        );
                    } else {
                        tree.render(host(), cx);
                    }
                };
                let mut driver = crate::tasks::TaskDriver::new(|| {});
                let mut tree = Reconciler::new();
                tree.attach_tasks(driver.scope());
                tree.render(host(), cx);
                driver.poll(64);
                assert_eq!(leases.polled.get(), 1);
                let original = leases.builds.borrow()[0].clone();
                let outer = tree.tasks_for(tree.resolve(&popup).unwrap());
                let neighbor = sibling.builds.borrow()[0].clone();
                let ancestor = tree.tasks_for(tree.root().unwrap());
                let region = tree
                    .popups
                    .values()
                    .map(|popup| popup.region)
                    .collect::<Vec<_>>();
                rebuild(&mut tree, cx, true);
                assert_eq!(leases.builds.borrow().len(), 1);
                assert_eq!(sibling.builds.borrow().len(), 1);

                anchor.set(Point::new(20.0, 20.0));
                rejected.set(true);
                rebuild(&mut tree, cx, false);
                assert_eq!(leases.builds.borrow().len(), 2);
                let abandoned = leases.builds.borrow().last().unwrap().clone();
                assert!(matches!(
                    abandoned.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
                drop(original.spawn(async {}).unwrap());
                drop(outer.spawn(async {}).unwrap());
                driver.poll(64);
                assert_eq!(leases.polled.get(), 1);
                assert!(tree.popups.values().any(|popup| {
                    matches!(popup.anchor, crate::PopupAnchor::Point(point) if point == Point::new(10.0, 10.0))
                }));

                let polled = Rc::new(Cell::new(false));
                let output = polled.clone();
                drop(
                    original
                        .spawn(async move {
                            output.set(true);
                        })
                        .unwrap(),
                );
                rejected.set(false);
                rebuild(&mut tree, cx, true);
                assert!(matches!(
                    original.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
                assert!(matches!(
                    outer.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
                assert!(tree.popups.values().all(|popup| popup.available));
                assert!(
                    tree.popups
                        .values()
                        .all(|popup| region.contains(&popup.region))
                );
                let renewed = leases.builds.borrow().last().unwrap().clone();
                drop(renewed.spawn(async {}).unwrap());
                driver.poll(64);
                assert!(!polled.get());
                assert_eq!(leases.polled.get(), 2);

                anchor.set(Point::new(f32::NAN, 10.0));
                rebuild(&mut tree, cx, true);
                assert!(tree.popups.values().all(|popup| !popup.available));
                assert!(matches!(
                    renewed.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
                let count = leases.builds.borrow().len();
                rebuild(&mut tree, cx, true);
                assert_eq!(leases.builds.borrow().len(), count);
                anchor.set(Point::new(30.0, 30.0));
                rejected.set(true);
                rebuild(&mut tree, cx, false);
                assert!(tree.popups.values().all(|popup| !popup.available));
                let rejected_reentry = leases.builds.borrow().last().unwrap().clone();
                assert!(matches!(
                    rejected_reentry.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
                driver.poll(64);
                assert_eq!(leases.polled.get(), 2);
                rejected.set(false);
                rebuild(&mut tree, cx, true);
                assert!(tree.popups.values().all(|popup| popup.available));
                let target = tree.resolve(&leases.root).unwrap();
                let event = crate::Event::PointerReleased {
                    pos: Point::ZERO,
                    button: crate::PointerButton::Primary,
                };
                let mut context = crate::EventCtx::new(&event, target, None);
                assert!(crate::input::handlers::dispatch(
                    &tree,
                    crate::EventKind::Click,
                    &mut context
                ));
                assert_eq!(*leases.events.borrow(), [(true, true)]);
                assert_eq!(leases.mounts.get(), 1);
                assert_eq!(leases.initializations.get(), 1);
                assert_eq!(sibling.mounts.get(), 1);
                drop(neighbor.spawn(async {}).unwrap());
                drop(ancestor.spawn(async {}).unwrap());
                assert!(matches!(
                    original.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
                assert!(matches!(
                    abandoned.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
            });
        }
    }

    #[test]
    fn an_outgoing_root_keeps_its_paint_slot_until_release() {
        use crate::foundation::geom::{Color, Rect};
        use crate::render::draw::{DrawList, paint_reconciler_into};

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let build = |key| div().key(Id::str(key)).background_color(Color::WHITE);
            reconciler.render(build("old"), cx);
            let old = reconciler.root().unwrap();
            let viewport = Rect::new(0.0, 0.0, 100.0, 100.0);
            reconciler
                .node_mut(old)
                .unwrap()
                .element
                .state
                .layout
                .border_box = viewport;
            reconciler.render(build("new"), cx);
            let new = reconciler.root().unwrap();
            reconciler
                .node_mut(new)
                .unwrap()
                .element
                .state
                .layout
                .border_box = viewport;
            assert_ne!(old, new);
            assert!(reconciler.node(old).unwrap().held);
            assert_eq!(reconciler.paint_roots().collect::<Vec<_>>(), [new, old]);

            let mut list = DrawList::new(viewport);
            paint_reconciler_into(&mut list, &reconciler, viewport);
            assert_eq!(list.owners.rects.as_slice(), &[new, old]);
            assert!(reconciler.release_held(old, cx));
            assert_eq!(reconciler.paint_roots().collect::<Vec<_>>(), [new]);
            assert!(reconciler.outgoing_roots.is_empty());
            paint_reconciler_into(&mut list, &reconciler, viewport);
            assert_eq!(list.owners.rects.as_slice(), &[new]);
        });
    }

    #[test]
    fn retained_paint_links_preserve_sibling_order_and_parent_context_until_release() {
        use crate::foundation::geom::{Color, Rect};
        use crate::render::draw::{DrawList, Op, paint_reconciler_into};

        with_cx(|cx| {
            let build = |keys: &[&'static str]| {
                let mut root = div().opacity(0.5).clip(crate::layout::Clip {
                    x: crate::layout::Overflow::Hidden,
                    y: crate::layout::Overflow::Hidden,
                });
                for key in keys {
                    root = root.child(div().key(Id::str(key)).background_color(Color::WHITE));
                }
                root
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build(&["a", "b", "c"]), cx);
            let root = reconciler.root().unwrap();
            let original = reconciler.node(root).unwrap().children.clone();
            let viewport = Rect::new(0.0, 0.0, 100.0, 100.0);
            for node in reconciler.arena.iter_mut() {
                node.element.state.layout.border_box = viewport;
            }
            reconciler
                .node_mut(original[1])
                .unwrap()
                .element
                .state
                .layout
                .border_box = Rect::new(0.0, 0.0, 150.0, 100.0);
            reconciler.render(build(&["a", "c"]), cx);
            assert_eq!(
                reconciler.node(root).unwrap().children.as_slice(),
                &[original[0], original[2]]
            );
            let mut list = DrawList::new(viewport);
            paint_reconciler_into(&mut list, &reconciler, viewport);
            assert_eq!(list.owners.rects.as_slice(), original.as_slice());
            assert!(matches!(list.ops.first(), Some(Op::PushLayer(_))));
            assert!(matches!(list.ops.get(1), Some(Op::PushClip(_))));
            assert!(matches!(
                list.ops.get(list.ops.len() - 2),
                Some(Op::PopClip)
            ));
            assert!(matches!(list.ops.last(), Some(Op::PopLayer)));
            assert_eq!(list.layers[0].opacity(), Some(0.5));
            assert_eq!(list.layers[0].bounds.size.w, 150.0);

            reconciler.render(build(&["c", "a"]), cx);
            assert_eq!(
                reconciler.paint_children(root),
                &[original[1], original[2], original[0]]
            );
            reconciler.render(build(&[]), cx);
            assert!(reconciler.node(root).unwrap().children.is_empty());
            paint_reconciler_into(&mut list, &reconciler, viewport);
            assert_eq!(
                list.owners.rects.as_slice(),
                &[original[1], original[2], original[0]]
            );
            assert!(matches!(list.ops.get(1), Some(Op::PushClip(_))));
            assert!(reconciler.release_held(original[1], cx));
            assert_eq!(reconciler.paint_children(root), &[original[2], original[0]]);
            assert!(!reconciler.advance_paint(cx));
            assert!(reconciler.paint_children.is_empty());
            paint_reconciler_into(&mut list, &reconciler, viewport);
            assert!(list.owners.rects.is_empty());

            reconciler.render(div().child(build(&["a", "b"])), cx);
            let root = reconciler.root().unwrap();
            let parent = reconciler.node(root).unwrap().children[0];
            let children = reconciler.node(parent).unwrap().children.clone();
            reconciler.render(div().child(build(&["a"])), cx);
            reconciler.render(div(), cx);
            assert!(reconciler.release_held(parent, cx));
            assert!(
                children
                    .iter()
                    .all(|child| reconciler.node(*child).is_none())
            );
            assert!(reconciler.held.is_empty());
            assert!(reconciler.retired_resources.is_empty());
            assert!(reconciler.paint_children.is_empty());
        });
    }

    #[test]
    fn a_removed_child_is_held_until_released_and_its_id_then_reads_stale() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let a = Id::str("a");
            let b = Id::str("b");
            reconciler.render_with_stats(
                KeyedHost {
                    first: Some(a),
                    second: Some(b),
                    reversed: false,
                },
                cx,
            );
            let root = reconciler.root().expect("root");
            let old = reconciler.node(root).expect("node").children[1];

            let stats = reconciler.render_with_stats(
                KeyedHost {
                    first: Some(a),
                    second: None,
                    reversed: false,
                },
                cx,
            );
            assert_eq!(stats.retired, 1);
            assert!(reconciler.held().contains(&old));
            assert!(reconciler.node(old).expect("held node").held);
            let inspector = reconciler.inspect();
            let held = inspector.element(old).unwrap();
            assert!(held.held());
            assert!(inspector.scope(held.declaring_scope()).is_none());

            let target = crate::render::paint::PaintStyle {
                opacity: 0.0,
                ..crate::render::paint::PaintStyle::BASE
            };
            reconciler
                .node_mut(root)
                .unwrap()
                .element
                .state
                .paint
                .retarget(
                    PaintProperty::Opacity,
                    &target,
                    crate::reactive::anim::AnimSpec::new(
                        10.0,
                        crate::reactive::anim::Easing::Linear,
                    ),
                );
            assert!(reconciler.advance_paint(cx));
            assert!(reconciler.held().is_empty());
            assert!(reconciler.node(old).is_none());
            assert!(reconciler.inspect().element(old).is_none());

            reconciler.render_with_stats(
                KeyedHost {
                    first: Some(a),
                    second: Some(Id::str("c")),
                    reversed: false,
                },
                cx,
            );
            let new = reconciler.node(root).expect("node").children[1];
            assert_ne!(new, old);
            assert_eq!(new.index(), old.index());
            assert!(new.generation() > old.generation());
        });
    }

    #[test]
    fn a_template_type_change_remounts_even_with_the_same_key() {
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(TypeSwitch { second: false }, cx);
            let root = reconciler.root().expect("root");
            let first = reconciler.node(root).expect("node").children[0];
            let first_route = reconciler.node(first).expect("first").route;
            assert_eq!(
                reconciler.node(first).expect("first").key,
                Some(Id::str("leaf"))
            );

            let stats = reconciler.render_with_stats(TypeSwitch { second: true }, cx);
            let second = reconciler.node(root).expect("node").children[0];
            assert_ne!(first, second);
            assert_ne!(reconciler.node(second).expect("second").route, first_route);
            assert_eq!(
                reconciler.node(second).expect("second").template,
                TemplateId::of::<LeafRow>()
            );
            assert!(reconciler.held().contains(&first));
            assert_eq!(stats.retired, 1);

            let mut reconciler = Reconciler::new();
            reconciler.render(div().child(div().key("field")), cx);
            let root = reconciler.root().unwrap();
            let container = reconciler.node(root).unwrap().children[0];
            reconciler.render(div().child(text("label").key("field")), cx);
            let label = reconciler.node(root).unwrap().children[0];
            assert_ne!(label, container);
            assert_eq!(reconciler.node(label).unwrap().key, Some(Id::of("field")));

            reconciler.render(
                div().child(crate::TextInput::new().text_value("initial").key("field")),
                cx,
            );
            let input = reconciler.node(root).unwrap().children[0];
            assert_ne!(input, label);
            let editor = reconciler.editor(input).unwrap();
            editor.update(|model| model.set_text("edited"));
            reconciler.render(
                div().child(
                    crate::TextInput::new()
                        .text_value("replacement seed")
                        .key("field"),
                ),
                cx,
            );
            assert_eq!(reconciler.node(root).unwrap().children[0], input);
            let retained = reconciler.editor(input).unwrap();
            assert!(retained.same_binding(&editor));
            retained.with(|model| assert_eq!(model.value().text, "edited"));

            reconciler.render(div().child(div().key("field")), cx);
            assert_ne!(reconciler.node(root).unwrap().children[0], input);
        });
    }

    #[test]
    fn retiring_a_generation_clears_only_its_own_paint_and_text_clocks() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::paint::PaintStyle;

        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        let signals = crate::SignalStore::shared();
        let target = PaintStyle {
            opacity: 0.0,
            ..PaintStyle::BASE
        };
        let metrics = TextMetrics {
            size: Some(20.0),
            ..TextMetrics::default()
        };
        let spec = AnimSpec::new(1.0, Easing::Linear);
        let build = |opacity, size| {
            div().child(
                text("body")
                    .key(Id::str("body"))
                    .opacity(opacity)
                    .font_size(size)
                    .transition(PaintProperty::Opacity, spec)
                    .transition_text(TextProperty::Size, spec),
            )
        };
        let (retired, live, retired_clock, live_clock);
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_signals(Rc::clone(&signals));
            reconciler.render(build(1.0, 10.0), &mut cx);
            let root = reconciler.root().unwrap();
            retired = reconciler.node(root).unwrap().children[0];
            let old = reconciler.node(retired).unwrap();
            retired_clock = animation_id(old);
            let retired_route = old.route;
            reconciler.render(build(0.0, 20.0), &mut cx);
            assert!(reconciler.advance_paint(&mut cx));
            reconciler.render(div(), &mut cx);
            reconciler.render(build(1.0, 10.0), &mut cx);
            live = reconciler.node(root).unwrap().children[0];
            reconciler.render(build(0.0, 20.0), &mut cx);
            let new = reconciler.node_mut(live).unwrap();
            live_clock = animation_id(new);
            new.element
                .state
                .paint
                .advance(cx.anim_mut(), live_clock, 0.25);
            new.element
                .state
                .text
                .advance(cx.anim_mut(), live_clock, 0.25);
            assert_eq!(new.route, retired_route);
        }
        let mut cx = Cx::new(&mut store, 0, 400, 200, 0.5, 0.25, 1.0, None);
        cx.attach_signals(signals);
        assert!(reconciler.advance_paint(&mut cx));
        assert!(reconciler.node(retired).is_none());
        let new = reconciler.node(live).unwrap();
        assert_eq!(new.element.state.paint.current.opacity, 0.75);
        assert_eq!(new.element.state.text.current.size, Some(12.5));
        let mut probe = PaintState::at(PaintStyle::BASE);
        probe.retarget(PaintProperty::Opacity, &target, spec);
        probe.advance(cx.anim_mut(), retired_clock, 0.5);
        assert_eq!(probe.current.opacity, 1.0);
        let mut text_probe = TextState::at(TextMetrics {
            size: Some(10.0),
            ..TextMetrics::default()
        });
        text_probe.retarget(TextProperty::Size, &metrics, spec);
        text_probe.advance(cx.anim_mut(), retired_clock, 0.5);
        assert_eq!(text_probe.current.size, Some(10.0));
    }

    #[test]
    fn font_relative_layout_values_follow_the_displayed_font_size() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::style::{LengthMath, RelativeLengths, StyleInput, StyleResolver, StyleSink};
        use crate::text::TextTransitions;
        use crate::view::Class;

        struct EmSizes;
        impl StyleResolver for EmSizes {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let large = input.element.has_class(Class::str("large"));
                let size = if large { 20.0 } else { 10.0 };
                sink.font_size(size);
                sink.width(crate::layout::AxisSize::sized(Len::Px(size * 2.0)));
                sink.padding(crate::layout::LenInsets::all(size));
                sink.border(Some((crate::Color::BLACK, size * 0.5)));
                let mut text = TextTransitions::NONE;
                text.set(TextProperty::Size, AnimSpec::new(1.0, Easing::Linear));
                sink.text_transitions(text);
                let mut relative = RelativeLengths::default();
                relative.set_layout(LayoutProperty::Width, LengthMath::em(2.0));
                relative.set_layout(LayoutProperty::BorderWidth, LengthMath::em(0.5));
                relative.set_padding(BoxSide::Left, LengthMath::em(1.0));
                sink.relative_lengths(Some(Box::new(relative)));
                Rc::new(())
            }
        }

        fn width(node: &Node) -> f32 {
            match &node.element.state.layout_anim.current.width.sizing {
                Sizing::Definite(Len::Px(value)) => *value,
                other => panic!("width is not definite pixels: {other:?}"),
            }
        }

        fn padding_left(node: &Node) -> f32 {
            match &node.element.state.layout_anim.current.padding.left {
                Len::Px(value) => *value,
                other => panic!("padding is not pixels: {other:?}"),
            }
        }

        let build = |large| div().class(if large { "large" } else { "small" });
        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(EmSizes)), None);
            reconciler.render(build(false), &mut cx);
            let root = reconciler.node(reconciler.root().unwrap()).unwrap();
            assert_eq!(width(root), 20.0);
            assert_eq!(padding_left(root), 10.0);
            assert_eq!(root.element.state.layout_anim.current.border.left, 5.0);
            assert_eq!(root.element.state.paint.current.border_width, Some(5.0));
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(EmSizes)), None);
            reconciler.render(build(true), &mut cx);
            assert!(reconciler.advance_paint(&mut cx));
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.5, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(EmSizes)), None);
            assert!(reconciler.advance_paint(&mut cx));
            let root = reconciler.node(reconciler.root().unwrap()).unwrap();
            assert_eq!(root.element.state.text.current.size, Some(15.0));
            assert_eq!(width(root), 30.0);
            assert_eq!(padding_left(root), 15.0);
            assert_eq!(root.element.state.layout_anim.current.border.left, 7.5);
            assert_eq!(root.element.state.paint.current.border_width, Some(7.5));
            assert_eq!(
                match &root.element.state.layout_anim.current.padding.right {
                    Len::Px(value) => *value,
                    other => panic!("padding is not pixels: {other:?}"),
                },
                20.0,
                "an edge without a relative source keeps its target"
            );
        }
    }

    #[test]
    fn a_local_layout_leg_wins_over_a_moving_font_basis() {
        use crate::layout::transition::LayoutTransitions;
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::style::{LengthMath, RelativeLengths, StyleInput, StyleResolver, StyleSink};
        use crate::text::TextTransitions;
        use crate::view::Class;

        struct EmSizes;
        impl StyleResolver for EmSizes {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let large = input.element.has_class(Class::str("large"));
                let size = if large { 20.0 } else { 10.0 };
                sink.font_size(size);
                sink.width(crate::layout::AxisSize::sized(Len::Px(size * 2.0)));
                let mut text = TextTransitions::NONE;
                text.set(TextProperty::Size, AnimSpec::new(1.0, Easing::Linear));
                sink.text_transitions(text);
                let mut layout = LayoutTransitions::NONE;
                layout.set(LayoutProperty::Width, AnimSpec::new(2.0, Easing::Linear));
                sink.layout_transitions(layout);
                let mut relative = RelativeLengths::default();
                relative.set_layout(LayoutProperty::Width, LengthMath::em(2.0));
                sink.relative_lengths(Some(Box::new(relative)));
                Rc::new(())
            }
        }

        fn width(node: &Node) -> f32 {
            match &node.element.state.layout_anim.current.width.sizing {
                Sizing::Definite(Len::Px(value)) => *value,
                other => panic!("width is not definite pixels: {other:?}"),
            }
        }

        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(EmSizes)), None);
            reconciler.render(div().class("small"), &mut cx);
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(EmSizes)), None);
            reconciler.render(div().class("large"), &mut cx);
            assert!(reconciler.advance_paint(&mut cx));
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.5, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(EmSizes)), None);
            assert!(reconciler.advance_paint(&mut cx));
            let root = reconciler.node(reconciler.root().unwrap()).unwrap();
            assert_eq!(root.element.state.text.current.size, Some(15.0));
            assert_eq!(width(root), 25.0, "the width leg keeps its own clock");
        }
    }

    #[test]
    fn font_relative_transforms_follow_the_displayed_font_size() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::transform::{TransformList, TransformOperation, TransformOrigin};
        use crate::style::{
            LengthMath, RelativeCorners, RelativeLengths, RelativeShadowLayer, RelativeShadows,
            RelativeTransform, RelativeTransformOperation, RelativeTransformOrigin, StyleInput,
            StyleResolver, StyleSink,
        };
        use crate::text::TextTransitions;
        use crate::view::Class;

        struct Transforms;
        impl StyleResolver for Transforms {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let large = input.element.has_class(Class::str("large"));
                let size = if large { 20.0 } else { 10.0 };
                sink.font_size(size);
                sink.transform(TransformList::new([TransformOperation::Translate {
                    x: Len::Px(size),
                    y: Len::Px(size * 2.0),
                }]));
                sink.transform_origin(TransformOrigin {
                    x: Len::Px(size * 3.0),
                    y: Len::Pct(50.0),
                });
                sink.outline(Some((crate::Color::BLACK, size * 0.5)));
                sink.outline_offset(size);
                sink.radius(crate::Corners {
                    tl: size,
                    tr: size * 2.0,
                    br: size * 3.0,
                    bl: size * 4.0,
                    shape: crate::CornerShape::ROUND,
                });
                sink.shadows(Some(crate::render::paint::ShadowList::new([
                    crate::tree::ShadowSpec::new(
                        crate::Color::BLACK,
                        size,
                        size * 2.0,
                        size * 0.5,
                        size * 0.25,
                        false,
                    ),
                ])));
                sink.row_gap(size);
                sink.column_gap(size * 2.0);
                sink.line_height(LineHeight::Px(size * 1.5));
                let mut text = TextTransitions::NONE;
                text.set(TextProperty::Size, AnimSpec::new(1.0, Easing::Linear));
                sink.text_transitions(text);
                let mut relative = RelativeLengths::default();
                relative.set_transform(Some(RelativeTransform::new([
                    RelativeTransformOperation::Translate {
                        x: LengthMath::em(1.0),
                        y: LengthMath::rem(2.0),
                    },
                ])));
                relative.set_transform_origin(RelativeTransformOrigin::new(
                    LengthMath::em(3.0),
                    LengthMath::percentage(50.0),
                ));
                relative.set_paint(PaintProperty::OutlineWidth, LengthMath::em(0.5));
                relative.set_paint(PaintProperty::OutlineOffset, LengthMath::rem(1.0));
                relative.set_radius(Some(RelativeCorners {
                    tl: Some(LengthMath::em(1.0)),
                    tr: Some(LengthMath::rem(2.0)),
                    br: Some(LengthMath::em(3.0)),
                    bl: Some(LengthMath::rem(4.0)),
                }));
                relative.set_shadows(RelativeShadows::new([Some(RelativeShadowLayer {
                    dx: Some(LengthMath::em(1.0)),
                    dy: Some(LengthMath::rem(2.0)),
                    blur: Some(LengthMath::em(0.5)),
                    spread: Some(LengthMath::percentage(10.0)),
                })]));
                relative.set_layout(LayoutProperty::RowGap, LengthMath::em(1.0));
                relative.set_layout(LayoutProperty::ColumnGap, LengthMath::rem(2.0));
                relative.set_text(TextProperty::LineHeight, LengthMath::percentage(150.0));
                sink.relative_lengths(Some(Box::new(relative)));
                Rc::new(())
            }
        }

        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Transforms)), None);
            reconciler.render(div().class("small"), &mut cx);
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Transforms)), None);
            reconciler.render(div().class("large"), &mut cx);
            assert!(reconciler.advance_paint(&mut cx));
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.5, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Transforms)), None);
            assert!(reconciler.advance_paint(&mut cx));
            let root = reconciler.node(reconciler.root().unwrap()).unwrap();
            assert_eq!(root.element.state.text.current.size, Some(15.0));
            assert_eq!(
                root.element.state.paint.current.transform.operations(),
                [TransformOperation::Translate {
                    x: Len::Px(15.0),
                    y: Len::Px(30.0),
                }]
            );
            assert_eq!(
                root.element.state.paint.current.transform_origin,
                TransformOrigin {
                    x: Len::Px(45.0),
                    y: Len::Pct(50.0),
                }
            );
            assert_eq!(root.element.state.paint.current.outline_width, Some(7.5));
            assert_eq!(root.element.state.paint.current.outline_offset, Some(15.0));
            let radius = root.element.state.paint.current.radius;
            assert_eq!(
                (radius.tl, radius.tr, radius.br, radius.bl),
                (15.0, 30.0, 45.0, 60.0)
            );
            let shadow = root.element.state.paint.displayed_shadow().as_slice()[0];
            assert_eq!(
                (shadow.dx, shadow.dy, shadow.blur, shadow.spread),
                (15.0, 30.0, 7.5, 1.5)
            );
            let layout = &root.element.state.layout_anim.current;
            assert_eq!((layout.row_gap, layout.column_gap), (15.0, 30.0));
            assert_eq!(
                root.element.state.text.current.line_height,
                Some(LineHeight::Px(22.5))
            );
        }
    }

    #[test]
    fn font_size_and_rem_follow_the_parent_and_root_displayed_fonts() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::style::{LengthMath, RelativeLengths, StyleInput, StyleResolver, StyleSink};
        use crate::text::TextTransitions;
        use crate::view::Class;

        struct Nested;
        impl StyleResolver for Nested {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let large = input.element.has_class(Class::str("large"));
                let size = if large { 20.0 } else { 10.0 };
                if input.element.has_class(Class::str("inner")) {
                    sink.font_size(size * 2.0);
                    sink.width(crate::layout::AxisSize::sized(Len::Px(size * 2.0)));
                    let mut relative = RelativeLengths::default();
                    relative.set_text(TextProperty::Size, LengthMath::em(2.0));
                    relative.set_layout(LayoutProperty::Width, LengthMath::rem(2.0));
                    sink.relative_lengths(Some(Box::new(relative)));
                } else {
                    sink.font_size(size);
                    let mut text = TextTransitions::NONE;
                    text.set(TextProperty::Size, AnimSpec::new(1.0, Easing::Linear));
                    sink.text_transitions(text);
                }
                Rc::new(())
            }
        }

        fn width(node: &Node) -> f32 {
            match &node.element.state.layout_anim.current.width.sizing {
                Sizing::Definite(Len::Px(value)) => *value,
                other => panic!("width is not definite pixels: {other:?}"),
            }
        }

        let build = |large| {
            div().class(if large { "large" } else { "small" }).child(
                div()
                    .class("inner")
                    .class(if large { "large" } else { "small" }),
            )
        };
        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Nested)), None);
            reconciler.render(build(false), &mut cx);
            let root = reconciler.node(reconciler.root().unwrap()).unwrap();
            let inner = reconciler.node(root.children[0]).unwrap();
            assert_eq!(inner.element.state.text.current.size, Some(20.0));
            assert_eq!(width(inner), 20.0);
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Nested)), None);
            reconciler.render(build(true), &mut cx);
            assert!(reconciler.advance_paint(&mut cx));
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.5, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Nested)), None);
            assert!(reconciler.advance_paint(&mut cx));
            let root = reconciler.node(reconciler.root().unwrap()).unwrap();
            let inner = reconciler.node(root.children[0]).unwrap();
            assert_eq!(root.element.state.text.current.size, Some(15.0));
            assert_eq!(inner.element.state.text.current.size, Some(30.0));
            assert_eq!(width(inner), 30.0);
        }
    }

    #[test]
    fn an_inherited_font_basis_freezes_with_a_retired_subtree() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::paint::PaintTransitions;
        use crate::style::{
            LengthMath, LengthMathOperation, RelativeLengths, StyleDependencies, StyleInput,
            StyleResolver, StyleSink,
        };
        use crate::text::TextTransitions;
        use crate::view::{Class, TransitionClasses};

        struct Values(f32);
        impl StyleResolver for Values {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let inherited = input.element.parent().is_some();
                let mut dependencies = StyleDependencies::NONE;
                dependencies.set_parent(TextProperty::Size, inherited);
                sink.dependencies(dependencies);
                sink.font_size(self.0);
                if inherited {
                    sink.width(crate::layout::AxisSize::sized(Len::Px(self.0 * 2.0)));
                    let mut relative = RelativeLengths::default();
                    relative.set_layout(
                        LayoutProperty::Width,
                        LengthMath::from_operations([
                            LengthMathOperation::Em(1.0),
                            LengthMathOperation::Rem(1.0),
                            LengthMathOperation::Add,
                        ]),
                    );
                    sink.relative_lengths(Some(Box::new(relative)));
                } else {
                    let mut text = TextTransitions::NONE;
                    text.set(TextProperty::Size, AnimSpec::new(1.0, Easing::Linear));
                    sink.text_transitions(text);
                }
                if input.element.has_class(Class::str("item-leave-to")) {
                    sink.opacity(0.0);
                    let mut paint = PaintTransitions::NONE;
                    paint.set(PaintProperty::Opacity, AnimSpec::new(2.0, Easing::Linear));
                    sink.transitions(paint);
                }
                Rc::new(())
            }
        }

        fn width(node: &Node) -> f32 {
            match &node.element.state.layout_anim.current.width.sizing {
                Sizing::Definite(Len::Px(value)) => *value,
                other => panic!("width is not definite pixels: {other:?}"),
            }
        }

        let build = |present: bool| {
            let root = div();
            if present {
                root.child(
                    div()
                        .key(Id::str("item"))
                        .transition_classes(TransitionClasses::named("item")),
                )
            } else {
                root
            }
        };
        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        for (size, present, now) in [(10.0, true, 0.0), (20.0, true, 0.0), (20.0, true, 0.5)] {
            let mut cx = Cx::new(&mut store, 0, 400, 200, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Values(size))), None);
            if let Some(root) = reconciler.root() {
                reconciler.arena.get_mut(root).expect("root").restyle =
                    crate::style::Restyle::Match;
            }
            reconciler.render(build(present), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let root = reconciler.root().expect("root");
        let item = reconciler.node(root).expect("root").children[0];
        assert_eq!(width(reconciler.node(item).expect("item")), 30.0);

        let size = 20.0;
        let mut cx = Cx::new(&mut store, 0, 400, 200, 0.5, 0.0, 1.0, None);
        cx.attach_style_resolver(Some(Rc::new(Values(size))), None);
        reconciler.arena.get_mut(root).expect("root").restyle = crate::style::Restyle::Match;
        reconciler.render(build(false), &mut cx);
        assert!(reconciler.node(item).expect("held item").held);

        let mut cx = Cx::new(&mut store, 0, 400, 200, 1.0, 0.5, 1.0, None);
        cx.attach_style_resolver(Some(Rc::new(Values(size))), None);
        reconciler.arena.get_mut(root).expect("root").restyle = crate::style::Restyle::Match;
        reconciler.render(build(false), &mut cx);
        assert!(reconciler.advance_paint(&mut cx));
        assert_eq!(
            width(reconciler.node(item).expect("held item")),
            30.0,
            "the retired subtree keeps the root basis it had when it detached"
        );
    }

    #[test]
    fn a_components_declaration_path_survives_renders_and_follows_its_key() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(probes(&seen, false), cx);
            reconciler.render_with_stats(probes(&seen, true), cx);
        });
        let seen = seen.borrow();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0], seen[3], "a keeps its path across a reorder");
        assert_eq!(seen[1], seen[2], "b keeps its path across a reorder");
        assert_ne!(seen[0], seen[1], "two keys take different paths");
    }

    #[test]
    fn enter_commits_start_then_owns_only_its_target_legs() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::paint::PaintTransitions;
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::text::TextTransitions;
        use crate::view::{Class, TransitionClasses};

        struct Stages;
        impl StyleResolver for Stages {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let from = Class::str("panel-enter-from");
                let start = input.element.has_class(from)
                    || input
                        .element
                        .ancestors()
                        .any(|ancestor| ancestor.has_class(from));
                let slow = input.element.has_class(Class::str("slow"));
                sink.opacity(if start {
                    0.0
                } else if slow {
                    0.25
                } else {
                    1.0
                });
                sink.font_size(if start { 10.0 } else { 20.0 });
                let spec = AnimSpec::new(
                    if slow {
                        10.0
                    } else if input.element.parent().is_none() {
                        1.0
                    } else {
                        2.0
                    },
                    Easing::Linear,
                );
                let mut paint = PaintTransitions::NONE;
                paint.set(PaintProperty::Opacity, spec);
                sink.transitions(paint);
                let mut text = TextTransitions::NONE;
                text.set(TextProperty::Size, spec);
                sink.text_transitions(text);
                Rc::new(())
            }
        }

        let build = |appear, slow| {
            let panel = div().transition_classes(TransitionClasses::named("panel").appear(appear));
            if slow { panel.class("slow") } else { panel }
        };
        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        for (now, rebuild, opacity, size, staged) in [
            (0.0, Some(false), 0.0, 10.0, true),
            (0.0, None, 0.0, 10.0, true),
            (0.1, None, 0.0, 10.0, true),
            (0.6, None, 0.5, 15.0, true),
            (0.6, Some(true), 0.5, 15.0, true),
            (1.1, None, 0.45, 20.0, false),
        ] {
            let mut cx = Cx::new(&mut store, 0, 400, 200, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Stages)), None);
            if let Some(slow) = rebuild {
                reconciler.render(build(true, slow), &mut cx);
            }
            assert!(reconciler.advance_paint(&mut cx));
            let root = reconciler.root().unwrap();
            let node = reconciler.node(root).unwrap();
            assert!(
                (node.element.state.paint.current.opacity - opacity).abs() < 0.0001,
                "at {now}: {} != {opacity}",
                node.element.state.paint.current.opacity
            );
            assert_eq!(node.element.state.text.current.size, Some(size));
            assert_eq!(reconciler.entering.contains_key(&root), staged);
            assert_eq!(node.element.state.runtime_classes.is_empty(), !staged);
        }

        let mut reconciler = Reconciler::new();
        let mut cx = Cx::new(&mut store, 0, 400, 200, 2.0, 0.0, 1.0, None);
        cx.attach_style_resolver(Some(Rc::new(Stages)), None);
        reconciler.render(build(false, false), &mut cx);
        assert!(!reconciler.advance_paint(&mut cx));
        let root = reconciler.root().unwrap();
        assert_eq!(
            reconciler
                .node(root)
                .unwrap()
                .element
                .state
                .paint
                .current
                .opacity,
            1.0
        );
        reconciler.render(div().child(build(false, false)), &mut cx);
        assert!(reconciler.advance_paint(&mut cx));
        let child = reconciler
            .node(reconciler.root().unwrap())
            .unwrap()
            .children[0];
        assert_eq!(
            reconciler
                .node(child)
                .unwrap()
                .element
                .state
                .paint
                .current
                .opacity,
            0.0
        );

        let mut descendants = Reconciler::new();
        let mut descendant_store = AnimStore::new();
        for now in [0.0, 0.1, 1.1, 2.1] {
            let mut cx = Cx::new(&mut descendant_store, 0, 400, 200, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::new(Stages)), None);
            if now == 0.0 {
                descendants.render(build(true, false).child(div()), &mut cx);
            }
            descendants.advance_paint(&mut cx);
            if now == 1.1 {
                assert!(!descendants.entering.is_empty());
                let child = descendants
                    .node(descendants.root().unwrap())
                    .unwrap()
                    .children[0];
                assert_eq!(
                    descendants
                        .node(child)
                        .unwrap()
                        .element
                        .state
                        .paint
                        .current
                        .opacity,
                    0.5
                );
            }
        }
        assert!(descendants.entering.is_empty());

        for classes in [
            TransitionClasses::named("panel"),
            TransitionClasses::default(),
        ] {
            let mut reconciler = Reconciler::new();
            let mut store = AnimStore::new();
            for now in [0.0, 0.1] {
                let mut cx = Cx::new(&mut store, 0, 400, 200, now, 0.0, 1.0, None);
                cx.attach_style_resolver(Some(Rc::new(Stages)), None);
                if now == 0.0 {
                    reconciler.render(
                        div().transition_classes(classes.clone().appear(true)),
                        &mut cx,
                    );
                } else {
                    cx.anim_mut()
                        .set_motion(crate::reactive::anim::MotionPreference::new(true, 1.0));
                }
                reconciler.advance_paint(&mut cx);
            }
            assert!(reconciler.entering.is_empty());
            let root = reconciler.root().unwrap();
            let node = reconciler.node(root).unwrap();
            assert!(node.element.state.runtime_classes.is_empty());
            assert_eq!(node.element.state.paint.current.opacity, 1.0);
            assert_eq!(node.element.state.text.current.size, Some(20.0));
        }
    }

    #[test]
    fn a_paint_shell_keeps_context_until_its_retired_descendant_finishes() {
        use crate::foundation::geom::{Color, Rect};
        use crate::layout::{Clip, Overflow};
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::draw::{DrawList, Op, paint_reconciler_into};
        use crate::render::paint::PaintTransitions;
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::view::{Class, TransitionClasses};

        struct Fade;
        impl StyleResolver for Fade {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let local = |name: &'static str| input.element.has_class(Class::str(name));
                let target = local("item-leave-to");
                sink.opacity(if local("outer") {
                    0.5
                } else if target {
                    0.0
                } else {
                    1.0
                });
                if target && local("item-leave-active") {
                    let mut transitions = PaintTransitions::NONE;
                    transitions.set(PaintProperty::Opacity, AnimSpec::new(10.0, Easing::Linear));
                    sink.transitions(transitions);
                }
                Rc::new(())
            }
        }

        let build = |with_outer: bool, with_item: bool| {
            let mut root = div().key(Id::str("root"));
            if with_outer {
                let mut outer = div()
                    .key(Id::str("outer"))
                    .class("outer")
                    .background_color(Color::WHITE)
                    .clip(Clip {
                        x: Overflow::Hidden,
                        y: Overflow::Hidden,
                    })
                    .child(div().key(Id::str("sibling")).background_color(Color::WHITE));
                if with_item {
                    outer = outer.child(
                        div()
                            .key(Id::str("branch"))
                            .background_color(Color::WHITE)
                            .child(
                                div()
                                    .key(Id::str("item"))
                                    .class("item")
                                    .background_color(Color::WHITE)
                                    .transition_classes(TransitionClasses::named("item")),
                            ),
                    );
                } else {
                    outer =
                        outer.child(div().key(Id::str("branch")).background_color(Color::WHITE));
                }
                let mut promoted = crate::view::Popup::new(Point::ZERO)
                    .key("promoted")
                    .background_color(Color::WHITE)
                    .child(div().background_color(Color::WHITE));
                if with_item {
                    promoted = promoted.child(
                        div()
                            .key("promoted-item")
                            .background_color(Color::WHITE)
                            .transition_classes(TransitionClasses::named("item")),
                    );
                }
                outer = outer.child(promoted);
                root = root.child(outer);
            }
            root
        };

        let viewport = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut store = AnimStore::new();
        let resolver: Rc<dyn StyleResolver> = Rc::new(Fade);
        let mut reconciler = Reconciler::new();
        let advance = |reconciler: &mut Reconciler,
                       store: &mut AnimStore,
                       now: f64,
                       outer: bool,
                       item: bool| {
            let mut cx = Cx::new(store, 0, 100, 100, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            reconciler.render(build(outer, item), &mut cx);
            for node in reconciler.arena.iter_mut() {
                node.element.state.layout.border_box = viewport;
            }
            reconciler.advance_paint(&mut cx);
        };

        advance(&mut reconciler, &mut store, 0.0, true, true);
        let root = reconciler.root().expect("root");
        let outer = reconciler.node(root).expect("root node").children[0];
        let children = reconciler.node(outer).expect("outer").children.clone();
        let sibling = children[0];
        let branch = children[1];
        let promoted = children[2];
        let item = reconciler.node(branch).expect("branch").children[0];
        let promoted_item = reconciler.node(promoted).unwrap().children[1];

        advance(&mut reconciler, &mut store, 0.1, true, false);
        advance(&mut reconciler, &mut store, 0.2, true, false);
        assert!(matches!(
            reconciler.leaving.get(&item).map(|stage| &stage.phase),
            Some(LeavePhase::Running)
        ));

        advance(&mut reconciler, &mut store, 0.3, false, false);
        let shell = reconciler.node(outer).expect("shell");
        assert!(shell.held);
        assert!(shell.paint_shell);
        assert!(reconciler.node(item).is_some());
        assert!(reconciler.node(sibling).is_some());
        assert!(reconciler.node(branch).is_some());

        let mut list = DrawList::new(viewport);
        paint_reconciler_into(&mut list, &reconciler, viewport);
        assert_eq!(list.owners.rects.as_slice(), &[item, promoted_item]);
        assert!(matches!(list.ops.first(), Some(Op::PushLayer(_))));
        assert!(matches!(list.ops.get(1), Some(Op::PushClip(_))));

        advance(&mut reconciler, &mut store, 100.0, false, false);
        assert!(reconciler.node(outer).is_none());
        assert!(reconciler.node(item).is_none());
        assert!(reconciler.node(sibling).is_none());
        assert!(reconciler.node(branch).is_none());
        assert!(reconciler.node(promoted).is_none());
        assert!(reconciler.promoted_roots().is_empty());
        assert!(reconciler.held.is_empty());
    }

    #[test]
    fn a_finished_ancestor_demotes_to_a_shell_for_a_slower_descendant() {
        use crate::foundation::geom::{Color, Rect};
        use crate::layout::{Clip, Overflow};
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::draw::{DrawList, Op, paint_reconciler_into};
        use crate::render::paint::PaintTransitions;
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::view::{Class, TransitionClasses};

        struct Fade;
        impl StyleResolver for Fade {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let local = |name: &'static str| input.element.has_class(Class::str(name));
                let outer_target = local("outer-leave-to");
                let item_target = local("item-leave-to");
                sink.opacity(if outer_target {
                    0.0
                } else if local("outer") {
                    0.5
                } else if item_target {
                    0.0
                } else {
                    1.0
                });
                let seconds = if outer_target && local("outer-leave-active") {
                    Some(1.0)
                } else if item_target && local("item-leave-active") {
                    Some(10.0)
                } else {
                    None
                };
                if let Some(seconds) = seconds {
                    let mut transitions = PaintTransitions::NONE;
                    transitions.set(
                        PaintProperty::Opacity,
                        AnimSpec::new(seconds, Easing::Linear),
                    );
                    sink.transitions(transitions);
                }
                Rc::new(())
            }
        }

        let build = |with_outer: bool, with_item: bool| {
            let mut root = div().key(Id::str("root"));
            if with_outer {
                let mut outer = div()
                    .key(Id::str("outer"))
                    .class("outer")
                    .background_color(Color::WHITE)
                    .clip(Clip {
                        x: Overflow::Hidden,
                        y: Overflow::Hidden,
                    })
                    .transition_classes(TransitionClasses::named("outer"));
                if with_item {
                    outer = outer.child(
                        div()
                            .key(Id::str("item"))
                            .class("item")
                            .background_color(Color::WHITE)
                            .transition_classes(TransitionClasses::named("item")),
                    );
                }
                root = root.child(outer);
            }
            root
        };

        let viewport = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut store = AnimStore::new();
        let resolver: Rc<dyn StyleResolver> = Rc::new(Fade);
        let mut reconciler = Reconciler::new();
        let advance = |reconciler: &mut Reconciler,
                       store: &mut AnimStore,
                       now: f64,
                       outer: bool,
                       item: bool| {
            let mut cx = Cx::new(store, 0, 100, 100, now, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            reconciler.render(build(outer, item), &mut cx);
            for node in reconciler.arena.iter_mut() {
                node.element.state.layout.border_box = viewport;
            }
            reconciler.advance_paint(&mut cx);
        };

        advance(&mut reconciler, &mut store, 0.0, true, true);
        let root = reconciler.root().expect("root");
        let outer = reconciler.node(root).expect("root node").children[0];
        let item = reconciler.node(outer).expect("outer").children[0];
        advance(&mut reconciler, &mut store, 0.1, true, false);
        advance(&mut reconciler, &mut store, 0.2, true, false);
        advance(&mut reconciler, &mut store, 0.3, false, false);
        advance(&mut reconciler, &mut store, 0.4, false, false);
        assert!(matches!(
            reconciler.leaving.get(&outer).map(|stage| &stage.phase),
            Some(LeavePhase::Running)
        ));
        assert!(matches!(
            reconciler.leaving.get(&item).map(|stage| &stage.phase),
            Some(LeavePhase::Running)
        ));

        advance(&mut reconciler, &mut store, 5.0, false, false);
        let shell = reconciler.node(outer).expect("shell");
        assert!(shell.held);
        assert!(shell.paint_shell);
        assert!(reconciler.node(item).is_some());

        let mut list = DrawList::new(viewport);
        paint_reconciler_into(&mut list, &reconciler, viewport);
        assert_eq!(list.owners.rects.as_slice(), &[item]);
        assert!(matches!(list.ops.first(), Some(Op::PushLayer(_))));
        assert!(matches!(list.ops.get(1), Some(Op::PushClip(_))));

        advance(&mut reconciler, &mut store, 20.0, false, false);
        assert!(reconciler.node(outer).is_none());
        assert!(reconciler.node(item).is_none());
        assert!(reconciler.held.is_empty());
    }

    #[test]
    fn leave_preserves_displayed_values_and_owns_only_its_target_tracks() {
        use crate::reactive::anim::{AnimSpec, Easing};
        use crate::render::paint::PaintTransitions;
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::text::TextTransitions;
        use crate::view::{Class, TransitionClasses};

        struct Stages;
        impl StyleResolver for Stages {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let has = |name: &'static str| {
                    let class = Class::str(name);
                    input.element.has_class(class)
                        || input
                            .element
                            .ancestors()
                            .any(|ancestor| ancestor.has_class(class))
                };
                let local = |name: &'static str| input.element.has_class(Class::str(name));
                let shell = input
                    .element
                    .ancestors()
                    .any(|ancestor| ancestor.has_class(Class::str("shell")));
                let enter_from = has("panel-enter-from");
                let enter_to = has("panel-enter-to");
                let leave_from = shell && has("panel-leave-from");
                let leave_to = shell && has("panel-leave-to");
                let lit = local("live") && local("lit");
                let panel = local("panel");

                sink.opacity(if panel {
                    if enter_from {
                        0.0
                    } else if enter_to {
                        1.0
                    } else if leave_to {
                        0.0
                    } else if leave_from {
                        0.9
                    } else {
                        0.4
                    }
                } else if lit {
                    0.0
                } else {
                    1.0
                });
                sink.font_size(if enter_from || leave_to {
                    10.0
                } else if leave_from {
                    30.0
                } else {
                    20.0
                });
                let spec = if lit {
                    Some(AnimSpec::new(8.0, Easing::Linear))
                } else if enter_to || leave_to {
                    Some(AnimSpec::new(1.0, Easing::Linear))
                } else {
                    None
                };
                if let Some(spec) = spec {
                    let mut paint = PaintTransitions::NONE;
                    paint.set(PaintProperty::Opacity, spec);
                    sink.transitions(paint);
                    let mut text = TextTransitions::NONE;
                    text.set(TextProperty::Size, spec);
                    sink.text_transitions(text);
                }
                Rc::new(())
            }
        }

        let build = |panel: bool, lit: bool, appear: bool| {
            let mut root = div().class("shell");
            if panel {
                root = root.child(
                    div()
                        .key(Id::str("panel"))
                        .class("panel")
                        .transition_classes(TransitionClasses::named("panel").appear(appear))
                        .child(text("panel").class("panel-label")),
                );
            }
            let live = div().key(Id::str("live")).class("live");
            root.child(if lit { live.class("lit") } else { live })
        };

        let mut store = AnimStore::new();
        let resolver: Rc<dyn StyleResolver> = Rc::new(Stages);
        let mut reconciler = Reconciler::new();
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            reconciler.render(build(true, false, false), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let root = reconciler.root().expect("root");
        let children = reconciler.node(root).expect("root").children.clone();
        let panel = children[0];
        let live = children[1];
        let label = reconciler.node(panel).expect("panel").children[0];
        assert_eq!(
            reconciler
                .node(panel)
                .expect("panel")
                .element
                .state
                .paint
                .current
                .opacity,
            0.4
        );
        assert_eq!(
            reconciler
                .node(label)
                .expect("label")
                .element
                .state
                .text
                .current
                .size,
            Some(20.0)
        );

        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            reconciler.render(build(false, true, false), &mut cx);
            let node = reconciler.node(panel).expect("held panel");
            assert!(node.held);
            assert_eq!(node.element.state.paint.current.opacity, 0.4);
            assert_eq!(
                reconciler
                    .node(label)
                    .expect("label")
                    .element
                    .state
                    .text
                    .current
                    .size,
                Some(20.0)
            );
            assert!(matches!(
                reconciler.leaving.get(&panel).map(|stage| &stage.phase),
                Some(LeavePhase::Start(None))
            ));
            assert!(reconciler.advance_paint(&mut cx));
            assert!(matches!(
                reconciler.leaving.get(&panel).map(|stage| &stage.phase),
                Some(LeavePhase::Start(Some(_)))
            ));
        }

        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.1, 0.1, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            assert!(reconciler.advance_paint(&mut cx));
            let node = reconciler.node(panel).expect("held panel");
            assert_eq!(node.element.state.paint.target.opacity, 0.0);
            assert_eq!(node.element.state.paint.current.opacity, 0.4);
            assert_eq!(
                reconciler
                    .node(label)
                    .expect("label")
                    .element
                    .state
                    .text
                    .target
                    .size,
                Some(10.0)
            );
            assert!(matches!(
                reconciler.leaving.get(&panel).map(|stage| &stage.phase),
                Some(LeavePhase::Running)
            ));
        }

        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.6, 0.6, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            assert!(reconciler.advance_paint(&mut cx));
            let opacity = reconciler
                .node(panel)
                .expect("held panel")
                .element
                .state
                .paint
                .current
                .opacity;
            assert!((opacity - 0.2).abs() < 0.0001, "{opacity}");
            assert_eq!(
                reconciler
                    .node(label)
                    .expect("label")
                    .element
                    .state
                    .text
                    .current
                    .size,
                Some(15.0)
            );
            assert!(reconciler.leaving.contains_key(&panel));
        }

        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 1.2, 1.2, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            assert!(reconciler.advance_paint(&mut cx));
            assert!(reconciler.node(panel).is_none());
            assert!(!reconciler.leaving.contains_key(&panel));
            assert!(reconciler.leaving.is_empty());
            let live = reconciler.node(live).expect("live sibling");
            assert!(live.element.state.paint.active());
            assert!(live.element.state.paint.current.opacity < 1.0);
        }

        let mut store = AnimStore::new();
        let mut reconciler = Reconciler::new();
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            reconciler.render(build(true, false, true), &mut cx);
            reconciler.advance_paint(&mut cx);
        }
        let root = reconciler.root().expect("root");
        let panel = reconciler.node(root).expect("root").children[0];
        let label = reconciler.node(panel).expect("panel").children[0];
        for now in [0.1, 0.6] {
            let mut cx = Cx::new(&mut store, 0, 400, 200, now, now as f32, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            assert!(reconciler.advance_paint(&mut cx));
        }
        let opacity = reconciler
            .node(panel)
            .expect("entering panel")
            .element
            .state
            .paint
            .current
            .opacity;
        assert!((opacity - 0.5).abs() < 0.0001, "{opacity}");
        assert_eq!(
            reconciler
                .node(label)
                .expect("label")
                .element
                .state
                .text
                .current
                .size,
            Some(15.0)
        );
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 0.6, 0.6, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            reconciler.render(build(false, true, true), &mut cx);
            let node = reconciler.node(panel).expect("held panel");
            assert!((node.element.state.paint.current.opacity - 0.5).abs() < 0.0001);
            assert_eq!(
                reconciler
                    .node(label)
                    .expect("label")
                    .element
                    .state
                    .text
                    .current
                    .size,
                Some(15.0)
            );
            assert!(matches!(
                reconciler.leaving.get(&panel).map(|stage| &stage.phase),
                Some(LeavePhase::Running)
            ));
            assert!(reconciler.advance_paint(&mut cx));
            assert!(
                (reconciler
                    .node(panel)
                    .unwrap()
                    .element
                    .state
                    .paint
                    .current
                    .opacity
                    - 0.5)
                    .abs()
                    < 0.0001
            );
        }
        {
            let mut cx = Cx::new(&mut store, 0, 400, 200, 1.7, 1.7, 1.0, None);
            cx.attach_style_resolver(Some(Rc::clone(&resolver)), None);
            reconciler.advance_paint(&mut cx);
            assert!(reconciler.node(panel).is_none());
        }
    }

    #[test]
    fn lifecycle_configuration_follows_transparent_roots_and_explicit_overrides() {
        use crate::view::{Component, TransitionClasses, View};

        #[derive(PartialEq, crate::Component)]
        struct Panel {
            #[ui(root)]
            root: crate::RootAttributes,
            branch: crate::Signal<bool>,
        }
        impl Component for Panel {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                Content(self.branch.clone())
            }
        }

        #[derive(PartialEq)]
        struct Content(crate::Signal<bool>);

        impl crate::view::ComponentDefinition for Content {}
        impl Component for Content {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                div()
                    .key(Id::of(self.0.get()))
                    .transition_classes(TransitionClasses::named("inner"))
            }
        }

        with_cx(|cx| {
            let signals = crate::SignalStore::shared();
            cx.attach_signals(Rc::clone(&signals));
            let branch = crate::Signal::new(&signals, Id::str("branch"), || false);
            let outer = TransitionClasses::named("outer").appear(true);
            let build = |setting: Option<Option<TransitionClasses>>| {
                let panel = Panel {
                    root: crate::RootAttributes::new(),
                    branch: branch.clone(),
                };
                match setting {
                    Some(classes) => panel.transition_classes(classes),
                    None => panel,
                }
            };
            let configuration = |reconciler: &Reconciler| {
                reconciler
                    .node(reconciler.root().unwrap())
                    .unwrap()
                    .element
                    .transition_classes
                    .clone()
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build(None), cx);
            assert_eq!(
                configuration(&reconciler),
                Some(TransitionClasses::named("inner"))
            );
            reconciler.render(build(Some(Some(outer.clone()))), cx);
            assert_eq!(configuration(&reconciler), Some(outer.clone()));
            branch.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(configuration(&reconciler), Some(outer));
            reconciler.render(build(Some(None)), cx);
            assert_eq!(configuration(&reconciler), None);
            reconciler.render(build(None), cx);
            assert_eq!(
                configuration(&reconciler),
                Some(TransitionClasses::named("inner"))
            );
        });
    }

    #[test]
    fn runtime_classes_match_descendants_without_mutating_author_facts() {
        use crate::foundation::geom::Color;
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::view::Class;

        struct RuntimeInk;
        impl StyleResolver for RuntimeInk {
            fn style(&self, input: StyleInput<'_>, sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                let runtime = Class::str("enter-active");
                let active = input.element.has_class(runtime)
                    || input
                        .element
                        .ancestors()
                        .any(|ancestor| ancestor.has_class(runtime));
                sink.ink(if active { Color::WHITE } else { Color::BLACK });
                Rc::new(())
            }
        }

        with_cx(|cx| {
            cx.attach_style_resolver(Some(Rc::new(RuntimeInk)), None);
            let build = || div().class("author").child(text("leaf"));
            let mut reconciler = Reconciler::new();
            reconciler.render(build(), cx);
            let root = reconciler.root().unwrap();
            let leaf = reconciler.node(root).unwrap().children[0];
            for active in [true, false] {
                let node = reconciler.node_mut(root).unwrap();
                node.element.state.runtime_classes = if active {
                    vec![Class::str("enter-active")]
                } else {
                    Vec::new()
                };
                node.restyle = crate::style::Restyle::Match;
                reconciler.render(build(), cx);
                assert_eq!(
                    paragraph(reconciler.node(leaf).unwrap()).ink(),
                    if active { Color::WHITE } else { Color::BLACK }
                );
                assert_eq!(
                    reconciler
                        .node(root)
                        .unwrap()
                        .style
                        .as_ref()
                        .unwrap()
                        .classes,
                    vec![Class::str("author")]
                );
            }
        });
    }

    #[test]
    fn inline_region_updates_rematerialize_only_the_receiving_paragraph() {
        use crate::Slotted;
        use crate::tree::element::span;
        use crate::view::{Child, Component, FocusScope, View, test_child_group};
        use crate::{Signal, SignalStore};

        #[derive(PartialEq, crate::Component)]
        struct InlineReceiver {
            #[ui(children, slots)]
            inputs: crate::ComponentInputs,
            runs: Rc<std::cell::Cell<usize>>,
            refresh: Signal<bool>,
        }
        impl Component for InlineReceiver {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                self.runs.set(self.runs.get() + 1);
                let children = cx.children();
                let empty = cx.slot("empty").unwrap();
                text(if self.refresh.get() {
                    "changed"
                } else {
                    "prefix"
                })
                .child(FocusScope::new().key("inline-focus").children([
                    Child::from(span("before")),
                    Child::from(empty.clone()),
                    Child::from(empty),
                    Child::from(children.clone()),
                    Child::from(span("middle")),
                    Child::from(children),
                    Child::from(span("after")),
                ]))
            }
        }

        with_cx(|cx| {
            let store = SignalStore::shared();
            cx.attach_signals(store.clone());
            let count = Signal::new(&store, Id::str("inline-count"), || 0usize);
            let parent_runs = Rc::new(std::cell::Cell::new(0));
            let refresh = Signal::new(&store, Id::str("inline-refresh"), || false);
            let child = {
                let count = count.clone();
                View::reactive(move |_| {
                    FocusScope::new().key("inline-output").children(
                        (0..count.get()).map(|index| Child::from(span(format!("{index}")).bold())),
                    )
                })
                .key("inline")
            };
            let page = View::from(
                InlineReceiver {
                    inputs: crate::ComponentInputs::new(),
                    runs: parent_runs.clone(),
                    refresh: refresh.clone(),
                }
                .slot("empty", crate::view::Children::default())
                .child(child)
                .child(span("projected"))
                .child(text("leaf").key("leaf")),
            );
            let mut reconciler = Reconciler::new();
            reconciler.render(page.clone(), cx);
            let root = reconciler.root().unwrap();
            for length in [2, 0, 1, 3] {
                count.set(length);
                assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
                assert_eq!(parent_runs.get(), 1);
                assert_eq!(reconciler.root(), Some(root));
                assert_eq!(reconciler.node_count(), 3);
                let node = reconciler.node(root).unwrap();
                let inline_scopes: Vec<_> = reconciler
                    .scopes
                    .values()
                    .filter(|scope| scope.focus.is_some())
                    .collect();
                assert_eq!(inline_scopes.len(), 3);
                assert_eq!(
                    inline_scopes
                        .iter()
                        .filter(|scope| { reconciler.focus_members[&scope.output].is_empty() })
                        .count(),
                    2
                );
                let receiver_scope = inline_scopes
                    .iter()
                    .find(|scope| !reconciler.focus_members[&scope.output].is_empty())
                    .unwrap();
                assert_eq!(
                    reconciler.focus_members[&receiver_scope.output],
                    node.children.iter().copied().collect(),
                );
                assert!(!reconciler.focus_members[&receiver_scope.output].contains(&root));
                let block = paragraph(node).block();
                let mut expected = vec!["prefix".to_owned(), "before".to_owned()];
                expected.extend((0..length).map(|index| index.to_string()));
                expected.extend(["projected".to_owned(), "middle".to_owned()]);
                expected.extend((0..length).map(|index| index.to_string()));
                expected.push("projected".to_owned());
                expected.push("after".to_owned());
                assert_eq!(
                    block.runs.iter().map(|run| &run.text).collect::<Vec<_>>(),
                    expected.iter().collect::<Vec<_>>()
                );
                assert!(
                    block.runs[2..2 + length]
                        .iter()
                        .all(|run| run.style.weight == crate::text::Weight::BOLD)
                );
                let inspector = reconciler.inspect();
                let mut projections = inspector.projections().collect::<Vec<_>>();
                projections.sort_by_key(|projection| projection.spans().start);
                assert_eq!(projections.len(), 4);
                assert!(
                    projections
                        .iter()
                        .all(|projection| projection.parent() == root)
                );
                assert_ne!(projections[0].placement(), projections[1].placement());
                assert_eq!(projections[0].spans(), 2..2);
                assert_eq!(projections[1].spans(), 2..2);
                assert_eq!(projections[2].spans(), 2..3 + length);
                assert_eq!(projections[3].spans(), 4 + length..5 + 2 * length);
                let outputs = projections
                    .iter()
                    .flat_map(|projection| projection.outputs())
                    .collect::<Vec<_>>();
                assert_eq!(outputs, node.children.as_slice());
                reconciler.render(page.clone(), cx);
                assert_eq!(parent_runs.get(), 1);
            }
            refresh.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(parent_runs.get(), 2);
            assert_eq!(
                body(reconciler.node(root).unwrap()),
                "changedbefore012projectedmiddle012projectedafter"
            );
            assert_eq!(reconciler.inspect().projections().count(), 4);

            count.set(0);
            let invalid_child = {
                let count = count.clone();
                View::reactive(move |_| {
                    test_child_group((0..count.get()).map(|_| Child::from(span("invalid"))))
                })
            };
            reconciler.render(div().child(invalid_child), cx);
            let root = reconciler.root().unwrap();
            count.set(1);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            assert_eq!(reconciler.root(), Some(root));
            assert!(reconciler.node(root).unwrap().children.is_empty());
            count.set(0);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(reconciler.root(), Some(root));
        });
    }

    #[test]
    fn empty_and_grouped_regions_replace_between_stable_siblings_without_parent_builds() {
        use crate::view::{FocusScope, RestoreFocus, View};
        use crate::{Signal, SignalStore};

        with_cx(|cx| {
            let store = SignalStore::shared();
            cx.attach_signals(store.clone());
            let count = Signal::new(&store, Id::str("group-count"), || 0usize);
            let looping = Signal::new(&store, Id::str("group-looping"), || false);
            let runs = Rc::new(std::cell::Cell::new(0));
            let locals = Rc::new(RefCell::new(Vec::new()));
            let group = {
                let count = count.clone();
                let runs = runs.clone();
                let locals = locals.clone();
                let looping = looping.clone();
                View::reactive(move |cx| {
                    runs.set(runs.get() + 1);
                    locals
                        .borrow_mut()
                        .push(cx.use_signal(Id::str("group-local"), || 7u32));
                    FocusScope::new()
                        .key("focus")
                        .loop_focus(looping.get())
                        .restore_focus(RestoreFocus::Previous)
                        .child(
                            FocusScope::new().key("nested").children(
                                (0..count.get())
                                    .map(|index| div().key(index).child(text(format!("{index}")))),
                            ),
                        )
                })
                .key("group")
            };
            let page_runs = Rc::new(std::cell::Cell::new(0));
            let reverse = Signal::new(&store, Id::str("group-reverse"), || false);
            let page = || {
                let page_runs = page_runs.clone();
                let reverse = reverse.clone();
                let group = group.clone();
                View::reactive(move |_| {
                    page_runs.set(page_runs.get() + 1);
                    if reverse.get() {
                        div()
                            .child(group.clone())
                            .child(text("before").key("before"))
                            .child(text("after").key("after"))
                    } else {
                        div()
                            .child(text("before").key("before"))
                            .child(group.clone())
                            .child(text("after").key("after"))
                    }
                })
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(page(), cx);
            let root = reconciler.root().unwrap();
            let siblings = reconciler.node(root).unwrap().children.clone();
            let before = siblings[0];
            let after = siblings[1];
            assert_eq!(reconciler.node_count(), 3);
            let reader = reconciler
                .scopes
                .values()
                .find(|scope| {
                    scope.parent != ROOT_SCOPE
                        && scope
                            .instance
                            .as_ref()
                            .is_some_and(NodeInstance::can_rebuild)
                })
                .unwrap()
                .path;
            let region = reconciler.scopes[&reader].output;
            let focus_path = reconciler
                .scopes
                .values()
                .find(|scope| scope.parent == reader && scope.focus.is_some())
                .unwrap()
                .path;
            let focus_region = reconciler.scopes[&focus_path].output;
            let nested_path = reconciler
                .scopes
                .values()
                .find(|scope| scope.parent == focus_path && scope.focus.is_some())
                .unwrap()
                .path;
            let nested_region = reconciler.scopes[&nested_path].output;
            assert!(reconciler.focus_members[&focus_region].is_empty());
            assert_ne!(focus_region, nested_region);
            assert!(reconciler.regions.root(focus_region).is_none());
            locals.borrow()[0].set(29);
            for length in [2, 1, 0, 3] {
                let parent_builds = page_runs.get();
                count.set(length);
                looping.set(length % 2 == 0);
                assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
                assert_eq!(page_runs.get(), parent_builds);
                let children = &reconciler.node(root).unwrap().children;
                assert_eq!(children.len(), length + 2);
                assert_eq!(children.first(), Some(&before));
                assert_eq!(children.last(), Some(&after));
                assert_eq!(reconciler.scopes[&reader].output, region);
                assert_eq!(reconciler.scopes[&focus_path].output, focus_region);
                assert_eq!(reconciler.scopes[&nested_path].output, nested_region);
                assert_eq!(reconciler.scopes[&focus_path].kind, ScopeKind::Focus);
                assert_eq!(
                    reconciler.scopes[&focus_path]
                        .focus
                        .as_ref()
                        .unwrap()
                        .loop_focus,
                    length % 2 == 0,
                );
                let members = &reconciler.focus_members[&focus_region];
                assert_eq!(members.len(), length * 2);
                assert_eq!(members, &reconciler.focus_members[&nested_region]);
                assert!(!members.contains(&before));
                assert!(!members.contains(&after));
                for child in &children[1..1 + length] {
                    assert!(members.contains(child));
                    assert!(members.contains(&reconciler.node(*child).unwrap().children[0]));
                }
                assert_eq!(
                    reconciler.regions.elements(region).as_slice(),
                    &children[1..1 + length]
                );
                reconciler.advance_paint(cx);
                assert_eq!(reconciler.node_count(), length * 2 + 3);
                let builds = runs.get();
                reconciler.render(page(), cx);
                assert_eq!(runs.get(), builds);
                assert_eq!(locals.borrow().last().unwrap().peek(), 29);
            }
            let outputs = reconciler.regions.elements(region);
            let builds = runs.get();
            reverse.set(true);
            reconciler.render(page(), cx);
            assert_eq!(runs.get(), builds);
            assert_eq!(
                &reconciler.node(root).unwrap().children[..3],
                outputs.as_slice()
            );
            count.set(0);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(
                reconciler.node(root).unwrap().children.as_slice(),
                [before, after]
            );
            reconciler.advance_paint(cx);
            reconciler.render(
                div()
                    .child(text("before").key("before"))
                    .child(text("after").key("after")),
                cx,
            );
            assert!(!reconciler.scopes.contains_key(&reader));
            assert!(!reconciler.focus_members.contains_key(&focus_region));
            assert!(!reconciler.focus_members.contains_key(&nested_region));
            reconciler.advance_paint(cx);
            assert!(reconciler.regions.elements(region).is_empty());
            locals.borrow().last().unwrap().set(42);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded
            );
            count.set(2);
            reverse.set(false);
            reconciler.render(page(), cx);
            let remounted = reconciler.scopes[&reader].output;
            let remounted_focus = reconciler.scopes[&focus_path].output;
            assert_ne!(remounted_focus, focus_region);
            assert!(!reconciler.focus_members.contains_key(&focus_region));
            let outgoing = reconciler.regions.elements(remounted);
            assert_eq!(outgoing.len(), 2);
            reconciler.render(div(), cx);
            assert!(!reconciler.scopes.contains_key(&reader));
            assert!(!reconciler.focus_members.contains_key(&remounted_focus));
            assert_eq!(reconciler.regions.elements(remounted), outgoing);
            reconciler.advance_paint(cx);
            assert!(
                outgoing
                    .iter()
                    .all(|output| reconciler.node(*output).is_none())
            );
            assert!(reconciler.regions.elements(remounted).is_empty());
            let blank = reconciler.root();
            reconciler.render(FocusScope::new().child(text("invalid")), cx);
            assert_eq!(reconciler.root(), blank);
            assert_eq!(reconciler.node_count(), 1);
            #[derive(PartialEq, crate::Component)]
            struct EmptyOutput {
                #[ui(root)]
                root: crate::RootAttributes,
            }
            impl crate::view::Component for EmptyOutput {
                fn view(&self, _: &mut Cx<'_>) -> impl Into<crate::view::View> {
                    FocusScope::new().child(text("not-an-attribute-root"))
                }
            }
            reconciler.render(
                div().child(
                    EmptyOutput {
                        root: crate::RootAttributes::new(),
                    }
                    .class("ambiguous"),
                ),
                cx,
            );
            assert_eq!(reconciler.root(), blank);
            assert_eq!(reconciler.node_count(), 1);
        });
    }

    #[test]
    fn dirty_output_rejection_preserves_all_targets_and_retry_dependencies() {
        use crate::tree::element::span;
        use crate::view::{FocusScope, View};
        use crate::{Signal, SignalStore};

        with_cx(|cx| {
            let store = SignalStore::shared();
            cx.attach_signals(store.clone());
            let revision = Signal::new(&store, Id::str("rejected-revision"), || 0u32);
            let valid = Signal::new(&store, Id::str("rejected-valid"), || true);
            let attempts = Rc::new(std::cell::Cell::new(0));
            let mut driver = crate::tasks::TaskDriver::new(|| {});
            let leases = Rc::new(RefCell::new(Vec::new()));
            let completed = Rc::new(RefCell::new(Vec::new()));
            let page = div().child({
                let mut children = crate::view::Children::default();
                for key in ["first", "second"] {
                    let revision = revision.clone();
                    let valid = valid.clone();
                    let attempts = attempts.clone();
                    let leases = leases.clone();
                    let completed = completed.clone();
                    children.push(
                        View::reactive(move |cx| {
                            let revision = revision.get();
                            let valid = valid.get();
                            attempts.set(attempts.get() + 1);
                            leases.borrow_mut().push(cx.tasks());
                            if valid {
                                cx.canvas(crate::render::draw::Canvas {
                                    id: crate::render::draw::CanvasId(if key == "first" {
                                        1
                                    } else {
                                        2
                                    }),
                                    size: (1, 1),
                                    version: 1,
                                    list: Default::default(),
                                });
                            }
                            if !valid {
                                cx.reborrow().copy_text("rejected");
                                cx.canvas(crate::render::draw::Canvas {
                                    id: crate::render::draw::CanvasId(99),
                                    size: (1, 1),
                                    version: 1,
                                    list: Default::default(),
                                });
                                let completed = completed.clone();
                                drop(
                                    cx.tasks()
                                        .spawn(async move {
                                            completed.borrow_mut().push("rejected");
                                        })
                                        .unwrap(),
                                );
                            }
                            if !valid && attempts.get() == 2 {
                                FocusScope::new()
                                    .contain_focus(!valid)
                                    .child(span("invalid"))
                            } else {
                                FocusScope::new()
                                    .contain_focus(!valid)
                                    .child(text(format!("{key}-{revision}")).key("output"))
                            }
                        })
                        .key(key),
                    );
                }
                children
            });
            let mut reconciler = Reconciler::new();
            reconciler.attach_tasks(driver.scope());
            reconciler.render(page.clone(), cx);
            let completed_before = completed.clone();
            drop(
                leases.borrow()[0]
                    .spawn(async move {
                        completed_before.borrow_mut().push("before");
                    })
                    .unwrap(),
            );
            cx.copy_text("before");
            cx.canvas(crate::render::draw::Canvas {
                id: crate::render::draw::CanvasId(7),
                size: (1, 1),
                version: 1,
                list: Default::default(),
            });
            let root = reconciler.root().unwrap();
            let children = reconciler.node(root).unwrap().children.clone();
            let scopes = reconciler
                .scopes
                .keys()
                .copied()
                .collect::<crate::foundation::collections::FastSet<_>>();
            let focus_members = reconciler.focus_members.clone();
            assert_eq!(focus_members.len(), 2);
            let members = focus_members
                .values()
                .flatten()
                .copied()
                .collect::<crate::foundation::collections::FastSet<_>>();
            assert_eq!(members, children.iter().copied().collect());
            attempts.set(0);
            valid.set(false);
            revision.set(1);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            assert_eq!(attempts.get(), 2);
            assert_eq!(reconciler.focus_members, focus_members);
            assert!(
                reconciler
                    .scopes
                    .values()
                    .filter_map(|scope| scope.focus.as_ref())
                    .all(|policy| !policy.contain_focus)
            );
            driver.poll(32);
            assert_eq!(*completed.borrow(), ["before"]);
            let copies = cx.take_copies();
            assert!(
                matches!(copies.as_slice(), [crate::input::clipboard::ClipboardContent::Text(value)] if value == "before")
            );
            assert_eq!(reconciler.node(root).unwrap().children, children);
            assert_eq!(
                children
                    .iter()
                    .map(|child| body(reconciler.node(*child).unwrap()))
                    .collect::<Vec<_>>(),
                ["first-0", "second-0"]
            );
            assert_eq!(
                reconciler
                    .scopes
                    .keys()
                    .copied()
                    .collect::<crate::foundation::collections::FastSet<_>>(),
                scopes
            );
            assert!(reconciler.held().is_empty());
            assert!(reconciler.restyle(cx));
            let mut canvases = cx
                .take_canvas_requests()
                .iter()
                .map(|canvas| canvas.id.0)
                .collect::<Vec<_>>();
            canvases.sort_unstable();
            assert_eq!(canvases, [1, 2, 7]);
            attempts.set(0);
            valid.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            let mut canvases = cx
                .take_canvas_requests()
                .iter()
                .map(|canvas| canvas.id.0)
                .collect::<Vec<_>>();
            canvases.sort_unstable();
            assert_eq!(canvases, [1, 2, 7]);
            drop(leases.borrow()[0].spawn(async {}).unwrap());
            assert_eq!(
                children
                    .iter()
                    .map(|child| body(reconciler.node(*child).unwrap()))
                    .collect::<Vec<_>>(),
                ["first-1", "second-1"]
            );
            revision.set(2);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(
                children
                    .iter()
                    .map(|child| body(reconciler.node(*child).unwrap()))
                    .collect::<Vec<_>>(),
                ["first-2", "second-2"]
            );
        });
    }

    #[test]
    fn rejected_full_build_preserves_dependencies_effects_and_retry_demand() {
        use crate::view::{View, test_child_group, test_group};

        let store = crate::SignalStore::shared();
        let revision = crate::Signal::new(&store, Id::str("full-retry-revision"), || 0);
        let mut reconciler = Reconciler::new();
        let mut driver = crate::tasks::TaskDriver::new(|| {});
        reconciler.attach_tasks(driver.scope());
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            reconciler.prepare_build(cx);
            let _ = revision.get();
            let _ = cx.hovered();
            reconciler.render(div().child(text("committed")), cx);
        });
        let original = reconciler.root().unwrap();
        let lease = Rc::new(RefCell::new(None));
        let completed = Rc::new(std::cell::Cell::new(false));
        let attempted = {
            let lease = lease.clone();
            let completed = completed.clone();
            View::reactive(move |cx| {
                *lease.borrow_mut() = Some(cx.tasks());
                let completed = completed.clone();
                drop(
                    cx.tasks()
                        .spawn(async move {
                            completed.set(true);
                        })
                        .unwrap(),
                );
                cx.request_paste();
                cx.update_menu(Id::str("rejected"), Vec::new());
                div()
            })
        };
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            cx.update_menu(Id::str("before"), Vec::new());
            reconciler.render(
                div().child(test_child_group([
                    attempted.clone().into(),
                    crate::tree::element::span("invalid").into(),
                ])),
                cx,
            );
            assert_eq!(reconciler.root(), Some(original));
            assert!(!cx.take_paste_request());
            assert_eq!(cx.take_menu_update().unwrap().owner, Id::str("before"));
        });
        driver.poll(32);
        assert!(!completed.get());
        assert!(matches!(
            lease.borrow().as_ref().unwrap().spawn(async {}),
            Err(crate::SpawnError::OwnerClosed)
        ));
        let rejected_lease = lease.borrow().as_ref().unwrap().clone();
        assert_eq!(reconciler.root_reads.len(), 2);
        revision.set(1);
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            reconciler.prepare_build(cx);
            let _ = revision.get();
            let _ = cx.hovered();
            reconciler.render(div().child(test_group([attempted.into()])), cx);
            assert!(cx.take_paste_request());
            drop(lease.borrow().as_ref().unwrap().spawn(async {}).unwrap());
        });
        driver.poll(32);
        assert!(completed.get());
        assert!(matches!(
            rejected_lease.spawn(async {}),
            Err(crate::SpawnError::OwnerClosed)
        ));
        revision.set(2);
        with_cx(|cx| {
            cx.attach_signals(store);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
        });
        let mut initial = Reconciler::new();
        with_cx(|cx| {
            initial.render(test_group([div().into(), div().into()]), cx);
            assert!(initial.root().is_none());
            assert_eq!(
                initial.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            initial.render(div(), cx);
            assert!(initial.root().is_some());
        });
    }

    #[test]
    fn nested_empty_regions_keep_placement_and_task_lifetimes() {
        use crate::view::{Component, View, test_group};
        use crate::{Signal, SignalStore, SpawnError, TaskScope};

        struct Worker {
            count: Signal<usize>,
            mounts: Rc<RefCell<Vec<(Id, TaskScope)>>>,
            unmounts: Rc<RefCell<Vec<Id>>>,
        }
        impl PartialEq for Worker {
            fn eq(&self, other: &Self) -> bool {
                self.count == other.count
                    && Rc::ptr_eq(&self.mounts, &other.mounts)
                    && Rc::ptr_eq(&self.unmounts, &other.unmounts)
            }
        }
        impl crate::view::ComponentDefinition for Worker {}
        impl Component for Worker {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                test_group(
                    (0..self.count.get())
                        .map(|index| text(format!("worker-{index}")).key(index).into()),
                )
            }

            fn on_mount(&self, cx: &mut Cx<'_>) {
                self.mounts.borrow_mut().push((cx.scope(), cx.tasks()));
            }

            fn on_unmount(&self, cx: &mut Cx<'_>) {
                assert!(matches!(
                    cx.tasks().spawn(async {}),
                    Err(SpawnError::OwnerClosed)
                ));
                self.unmounts.borrow_mut().push(cx.scope());
            }
        }

        with_cx(|cx| {
            let store = SignalStore::shared();
            cx.attach_signals(store.clone());
            let count = Signal::new(&store, Id::str("nested-count"), || 0usize);
            let prefix = Signal::new(&store, Id::str("nested-prefix"), || 1usize);
            let visible = Signal::new(&store, Id::str("nested-visible"), || true);
            let mounts = Rc::new(RefCell::new(Vec::new()));
            let unmounts = Rc::new(RefCell::new(Vec::new()));
            let parent_runs = Rc::new(std::cell::Cell::new(0));
            let group = test_group([
                {
                    let prefix = prefix.clone();
                    View::reactive(move |_| {
                        test_group(
                            (0..prefix.get())
                                .map(|index| text(format!("prefix-{index}")).key(index).into()),
                        )
                    })
                    .into()
                },
                test_group([
                    text("inner-before").into(),
                    View::from(Worker {
                        count: count.clone(),
                        mounts: mounts.clone(),
                        unmounts: unmounts.clone(),
                    })
                    .key("worker"),
                    text("inner-after").into(),
                ]),
            ]);
            let page = {
                let visible = visible.clone();
                let parent_runs = parent_runs.clone();
                View::reactive(move |_| {
                    parent_runs.set(parent_runs.get() + 1);
                    let root = div().child(text("before").key("before"));
                    let root = if visible.get() {
                        root.child(group.clone())
                    } else {
                        root
                    };
                    root.child(text("after").key("after"))
                })
            };
            let mut driver = crate::tasks::TaskDriver::new(|| {});
            let mut reconciler = Reconciler::new();
            reconciler.attach_tasks(driver.scope());
            reconciler.render(page.clone(), cx);
            let root = reconciler.root().unwrap();
            let initial = reconciler.node(root).unwrap().children.clone();
            let (worker, lease) = mounts.borrow()[0].clone();
            let region = reconciler.scopes[&worker].output;
            let completed = Rc::new(std::cell::Cell::new(0));
            for (prefix_length, length) in [(1, 2), (3, 2), (2, 0), (0, 3), (2, 0)] {
                prefix.set(prefix_length);
                count.set(length);
                assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
                assert_eq!(parent_runs.get(), 1);
                let children = &reconciler.node(root).unwrap().children;
                let mut expected = vec!["before".to_owned()];
                expected.extend((0..prefix_length).map(|index| format!("prefix-{index}")));
                expected.push("inner-before".to_owned());
                expected.extend((0..length).map(|index| format!("worker-{index}")));
                expected.extend(["inner-after".to_owned(), "after".to_owned()]);
                assert_eq!(
                    children
                        .iter()
                        .map(|child| body(reconciler.node(*child).unwrap()))
                        .collect::<Vec<_>>(),
                    expected
                );
                assert_eq!(children.first(), initial.first());
                assert_eq!(children.last(), initial.last());
                assert_eq!(children[prefix_length + 1], initial[2]);
                assert_eq!(children[children.len() - 2], initial[3]);
                assert_eq!(reconciler.scopes[&worker].output, region);
                let output = completed.clone();
                drop(
                    lease
                        .spawn(async move {
                            output.set(output.get() + 1);
                        })
                        .unwrap(),
                );
                driver.poll(8);
                reconciler.advance_paint(cx);
            }
            assert_eq!(completed.get(), 5);
            assert_eq!(mounts.borrow().len(), 1);
            let output = completed.clone();
            drop(
                lease
                    .spawn(async move {
                        output.set(99);
                    })
                    .unwrap(),
            );
            visible.set(false);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert!(!reconciler.scopes.contains_key(&worker));
            assert!(matches!(
                lease.spawn(async {}),
                Err(SpawnError::OwnerClosed)
            ));
            driver.poll(8);
            assert_eq!(completed.get(), 5);
            visible.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            let (remounted, live) = mounts.borrow()[1].clone();
            assert_eq!(remounted, worker);
            assert_ne!(reconciler.scopes[&worker].output, region);
            reconciler.advance_paint(cx);
            assert_eq!(unmounts.borrow().as_slice(), [worker]);
            let output = completed.clone();
            drop(
                live.spawn(async move {
                    output.set(6);
                })
                .unwrap(),
            );
            driver.poll(8);
            assert_eq!(completed.get(), 6);
            assert!(matches!(
                lease.spawn(async {}),
                Err(SpawnError::OwnerClosed)
            ));
            count.set(1);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(mounts.borrow().len(), 2);
        });
    }

    #[test]
    fn transparent_scopes_keep_state_and_lifecycle_when_the_output_root_changes() {
        use crate::view::{Component, View};
        use crate::{Signal, SignalStore};

        #[derive(PartialEq)]
        struct Child {
            branch: Signal<bool>,
            runs: Rc<RefCell<Vec<(Id, Signal<u32>)>>>,
            hooks: Rc<RefCell<Vec<(&'static str, Id)>>>,
        }

        impl crate::view::ComponentDefinition for Child {}
        impl Component for Child {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let local = cx.use_signal(Id::str("local"), || 7u32);
                self.runs.borrow_mut().push((cx.scope(), local));
                if self.branch.get() {
                    View::from(div().key("output"))
                } else {
                    View::from(text("child").key("output"))
                }
            }

            fn on_mount(&self, cx: &mut Cx<'_>) {
                self.hooks.borrow_mut().push(("child mount", cx.scope()));
            }

            fn on_unmount(&self, cx: &mut Cx<'_>) {
                self.hooks.borrow_mut().push(("child unmount", cx.scope()));
            }
        }

        #[derive(PartialEq, crate::Component)]
        struct Parent {
            #[ui(root)]
            root: crate::RootAttributes,
            #[ui(key)]
            identity: crate::Identity,
            branch: Signal<bool>,
            parent_runs: Rc<RefCell<Vec<(Id, Signal<u32>)>>>,
            child_runs: Rc<RefCell<Vec<(Id, Signal<u32>)>>>,
            hooks: Rc<RefCell<Vec<(&'static str, Id)>>>,
        }

        impl Component for Parent {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let local = cx.use_signal(Id::str("local"), || 11u32);
                self.parent_runs.borrow_mut().push((cx.scope(), local));
                Child {
                    branch: self.branch.clone(),
                    runs: Rc::clone(&self.child_runs),
                    hooks: Rc::clone(&self.hooks),
                }
            }

            fn on_mount(&self, cx: &mut Cx<'_>) {
                self.hooks.borrow_mut().push(("parent mount", cx.scope()));
            }

            fn on_unmount(&self, cx: &mut Cx<'_>) {
                self.hooks.borrow_mut().push(("parent unmount", cx.scope()));
            }
        }

        with_cx(|cx| {
            let signals = SignalStore::shared();
            cx.attach_signals(Rc::clone(&signals));
            let branch = Signal::new(&signals, Id::str("branch"), || false);
            let parent_runs = Rc::new(RefCell::new(Vec::new()));
            let child_runs = Rc::new(RefCell::new(Vec::new()));
            let hooks = Rc::new(RefCell::new(Vec::new()));
            let build = |key| {
                Parent {
                    root: crate::RootAttributes::new(),
                    identity: crate::Identity::new(),
                    branch: branch.clone(),
                    parent_runs: Rc::clone(&parent_runs),
                    child_runs: Rc::clone(&child_runs),
                    hooks: Rc::clone(&hooks),
                }
                .key(key)
                .class("outer")
            };
            let mut reconciler = Reconciler::new();
            let page = |key| {
                div()
                    .child(text("before"))
                    .child(build(key))
                    .child(text("after"))
            };
            reconciler.render(page("parent"), cx);
            let page_root = reconciler.root().unwrap();
            let children = reconciler.node(page_root).unwrap().children.clone();
            let first = children[1];
            assert_eq!(reconciler.node(first).unwrap().key, Some(Id::of("output")));
            let parent_scope = parent_runs.borrow()[0].0;
            let child_scope = child_runs.borrow()[0].0;
            assert_ne!(parent_scope, child_scope);
            let parent_region = reconciler.scopes[&parent_scope].output;
            let child_region = reconciler.scopes[&child_scope].output;
            assert_ne!(parent_region, child_region);
            let inspector = reconciler.inspect();
            let parent_info = inspector
                .scopes()
                .find(|scope| scope.path().as_id() == parent_scope)
                .unwrap();
            let child_info = inspector
                .scopes()
                .find(|scope| scope.path().as_id() == child_scope)
                .unwrap();
            let parent_path = parent_info.path();
            let child_path = child_info.path();
            assert_eq!(
                parent_info.component_name(),
                Some(std::any::type_name::<Parent>())
            );
            assert_eq!(
                child_info.component_name(),
                Some(std::any::type_name::<Child>())
            );
            assert_eq!(child_info.parent(), Some(parent_path));
            assert_eq!(
                parent_info.kind(),
                crate::tree::inspect::ScopeKind::Component
            );
            assert_eq!(parent_info.outputs().collect::<Vec<_>>(), [first]);
            assert_eq!(child_info.outputs().collect::<Vec<_>>(), [first]);
            assert_eq!(inspector.root(), Some(page_root));
            assert_eq!(inspector.elements().count(), reconciler.node_count());
            assert_eq!(reconciler.node_count(), 4, "scopes add no element boxes");
            assert_eq!(
                reconciler.component_scopes(first),
                [child_scope, parent_scope]
            );
            let local = child_runs.borrow()[0].1.clone();
            local.set(29);
            branch.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(reconciler.root(), Some(page_root));
            let second = reconciler.node(page_root).unwrap().children[1];
            assert_eq!(reconciler.scopes[&parent_scope].output, parent_region);
            assert_eq!(reconciler.scopes[&child_scope].output, child_region);
            assert_eq!(reconciler.node(second).unwrap().key, Some(Id::of("output")));
            assert_eq!(
                reconciler.node(page_root).unwrap().children.as_slice(),
                &[children[0], second, children[2]]
            );
            assert_ne!(first, second, "the root declaration family is respected");
            assert_eq!(
                reconciler
                    .inspect()
                    .scope(parent_path)
                    .unwrap()
                    .outputs()
                    .collect::<Vec<_>>(),
                [second]
            );
            assert_eq!(
                reconciler
                    .inspect()
                    .scope(child_path)
                    .unwrap()
                    .outputs()
                    .collect::<Vec<_>>(),
                [second]
            );
            assert_eq!(
                parent_runs.borrow().len(),
                1,
                "the parent did not read branch"
            );
            assert_eq!(child_runs.borrow().len(), 2);
            assert_eq!(child_runs.borrow()[1].0, child_scope);
            assert_eq!(child_runs.borrow()[1].1.peek(), 29);
            assert_eq!(parent_runs.borrow()[0].1.peek(), 11);
            assert!(
                reconciler
                    .node(second)
                    .unwrap()
                    .style
                    .as_ref()
                    .unwrap()
                    .classes
                    .contains(&crate::view::Class::str("outer"))
            );
            reconciler.advance_paint(cx);
            assert!(reconciler.node(first).is_none());
            assert_eq!(
                *hooks.borrow(),
                [("child mount", child_scope), ("parent mount", parent_scope)]
            );
            reconciler.render(page("replacement"), cx);
            assert!(reconciler.inspect().scope(parent_path).is_none());
            assert!(reconciler.inspect().scope(child_path).is_none());
            assert_eq!(reconciler.regions.single(parent_region), Some(second));
            assert_eq!(reconciler.regions.single(child_region), Some(second));
            assert_eq!(child_runs.borrow().last().unwrap().1.peek(), 7);
            reconciler.advance_paint(cx);
            assert!(reconciler.node(second).is_none());
            assert_eq!(reconciler.regions.single(parent_region), None);
            assert_eq!(reconciler.regions.single(child_region), None);
            let entries = hooks.borrow();
            assert_eq!(
                &entries[entries.len() - 2..],
                &[
                    ("child unmount", child_scope),
                    ("parent unmount", parent_scope)
                ]
            );
            drop(entries);
            let hooks_after_release = hooks.borrow().len();
            reconciler.advance_paint(cx);
            assert_eq!(hooks.borrow().len(), hooks_after_release);
            reconciler.render(page("parent"), cx);
            let remounted_region = reconciler.scopes[&parent_scope].output;
            let remounted_output = reconciler.node(page_root).unwrap().children[1];
            assert_ne!(remounted_region, parent_region);
            assert_eq!(reconciler.regions.single(parent_region), None);
            assert_eq!(reconciler.regions.single(child_region), None);
            assert_eq!(
                reconciler.regions.single(remounted_region),
                Some(remounted_output)
            );
        });
    }

    struct Handled {
        stamp: u32,
        log: Rc<RefCell<Vec<u32>>>,
    }

    test_declaration!(Handled);
    impl Handled {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let id = div().declare(cx, tree);
            let log = Rc::clone(&self.log);
            let stamp = self.stamp;
            tree.handlers_mut(id)
                .on_click(move |_| log.borrow_mut().push(stamp));
            id
        }
    }

    #[test]
    fn a_rebuilt_handler_is_installed_without_marking_the_node_changed() {
        use crate::input::event::{Event, PointerButton};
        use crate::input::handlers::{EventCtx, EventKind};

        let log = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let first = reconciler.render_with_stats(
                Handled {
                    stamp: 1,
                    log: Rc::clone(&log),
                },
                cx,
            );
            assert_eq!(first.mounted, 1);
            let root = reconciler.root().expect("root");
            let event = Event::PointerReleased {
                pos: crate::foundation::geom::Point::ZERO,
                button: PointerButton::Primary,
            };

            let mut ctx = EventCtx::new(&event, root, None);
            reconciler
                .node(root)
                .expect("root")
                .handlers
                .dispatch(EventKind::Click, &mut ctx);
            assert_eq!(*log.borrow(), [1]);

            let second = reconciler.render_with_stats(
                Handled {
                    stamp: 2,
                    log: Rc::clone(&log),
                },
                cx,
            );
            assert_eq!(second.mounted, 0);
            assert_eq!(second.updated, 0, "a fresh closure is behaviour, not data");

            let mut ctx = EventCtx::new(&event, root, None);
            reconciler
                .node(root)
                .expect("root")
                .handlers
                .dispatch(EventKind::Click, &mut ctx);
            assert_eq!(*log.borrow(), [1, 2], "the node runs this frame's handler");
        });
    }

    /// Reads one signal, hashes one prop, and logs every declaration it runs.
    struct Skippable {
        value: u32,
        count: crate::reactive::signal::Signal<i32>,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    test_declaration!(Skippable, |_| None, Skippable::props_fingerprint);
    impl Skippable {
        fn props_fingerprint(&self) -> Option<u64> {
            Some(crate::tree::template::props_hash(&self.value))
        }

        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            self.log.borrow_mut().push("declare");
            let count = self.count.get();
            let id = text(if count == 0 { "zero" } else { "nonzero" }).declare(cx, tree);
            let log = Rc::clone(&self.log);
            tree.handlers_mut(id)
                .on_click(move |_| log.borrow_mut().push("click"));
            id
        }
    }

    /// Always declares; the child is the one that may be reused.
    struct SkippableHost {
        value: u32,
        count: crate::reactive::signal::Signal<i32>,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    test_declaration!(SkippableHost);
    impl SkippableHost {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().declare(cx, tree);
            let child = Skippable {
                value: self.value,
                count: self.count,
                log: self.log,
            }
            .build(cx, tree);
            tree.child(root, child);
            root
        }
    }

    /// A component is reused exactly while its reads and its props are unchanged; a
    /// reused component keeps the handlers its last declaration installed.
    #[test]
    fn a_component_whose_reads_and_props_hold_is_not_declared_again() {
        use crate::input::event::{Event, PointerButton};
        use crate::input::handlers::{EventCtx, EventKind};
        use crate::reactive::signal::{Signal, SignalStore};

        let log = Rc::new(RefCell::new(Vec::new()));
        let store = SignalStore::shared();
        let count = Signal::new(&store, Id::str("count"), || 0i32);
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            let mut reconciler = Reconciler::new();
            let host = |value| SkippableHost {
                value,
                count: count.clone(),
                log: Rc::clone(&log),
            };

            let first = reconciler.render_with_stats(host(1), cx);
            assert_eq!(first.mounted, 2);
            assert_eq!(*log.borrow(), ["declare"]);

            let second = reconciler.render_with_stats(host(1), cx);
            assert_eq!(second.skipped, 1, "neither its reads nor its props moved");
            assert_eq!(second.updated, 0, "a reused subtree is not re-diffed");
            assert_eq!(*log.borrow(), ["declare"], "the clean component never ran");

            let root = reconciler.root().expect("root");
            let child = reconciler.node(root).expect("root").children[0];
            let event = Event::PointerReleased {
                pos: crate::foundation::geom::Point::ZERO,
                button: PointerButton::Primary,
            };
            let mut ctx = EventCtx::new(&event, child, None);
            reconciler
                .node(child)
                .expect("child")
                .handlers
                .dispatch(EventKind::Click, &mut ctx);
            assert_eq!(
                *log.borrow(),
                ["declare", "click"],
                "a skipped component keeps its handlers"
            );

            count.update(|n| *n += 1);
            let third = reconciler.render_with_stats(host(1), cx);
            assert_eq!(third.skipped, 0, "its signal changed");
            assert_eq!(*log.borrow(), ["declare", "click", "declare"]);

            let fourth = reconciler.render_with_stats(host(2), cx);
            assert_eq!(fourth.skipped, 0, "its props changed");
            assert_eq!(log.borrow().len(), 4);
        });
    }

    #[test]
    fn event_composites_and_popup_endpoints_keep_latest_behavior_without_rebuilding() {
        use crate::{Component, EventHandler, EventProps, Popup, View};
        use std::cell::Cell;
        #[derive(Clone, PartialEq, crate::Component)]
        struct Receiver {
            #[ui(events)]
            action: EventHandler<()>,
            runs: Rc<Cell<usize>>,
            handles: Rc<RefCell<Vec<EventHandler<()>>>>,
        }
        impl Component for Receiver {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                self.runs.set(self.runs.get() + 1);
                self.handles.borrow_mut().push(self.action.clone());
                div()
            }
        }
        #[derive(Clone, PartialEq, crate::Component)]
        #[ui(view_eq = Wrapper::reusable)]
        struct Wrapper {
            #[ui(events)]
            receiver: Receiver,
            can_reuse: Rc<Cell<bool>>,
            runs: Rc<Cell<usize>>,
        }
        impl Wrapper {
            fn reusable(&self, _: &Self) -> bool {
                self.can_reuse.get()
            }
        }
        impl Component for Wrapper {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                self.runs.set(self.runs.get() + 1);
                self.receiver.clone()
            }
        }
        with_cx(|cx| {
            let mut tree = Reconciler::new();
            let calls = Rc::new(Cell::new(0));
            let runs = Rc::new(Cell::new(0));
            let wrappers = Rc::new(Cell::new(0));
            let handles = Rc::new(RefCell::new(Vec::new()));
            let can_reuse = Rc::new(Cell::new(true));
            let recipe = |value| Wrapper {
                receiver: Receiver {
                    action: EventHandler::new({
                        let calls = calls.clone();
                        move |_| calls.set(value)
                    }),
                    runs: runs.clone(),
                    handles: handles.clone(),
                },
                can_reuse: can_reuse.clone(),
                runs: wrappers.clone(),
            };
            tree.render(recipe(1), cx);
            let old = handles.borrow()[0].clone();
            tree.render(recipe(2), cx);
            assert_eq!((runs.get(), wrappers.get()), (1, 1));
            old.try_emit(()).unwrap();
            assert_eq!(calls.get(), 2);
            can_reuse.set(false);
            tree.render(recipe(3), cx);
            assert_eq!(wrappers.get(), 2, "custom comparison can veto event reuse");
            old.try_emit(()).unwrap();
            assert_eq!(calls.get(), 3);
            assert!(!EventProps::same_view(&recipe(3), &recipe(3)));
            let popup = |value| {
                Popup::centered()
                    .on_dismiss_event(EventHandler::new({
                        let calls = calls.clone();
                        move |_| calls.set(value)
                    }))
                    .child(div())
            };
            tree.render(popup(4), cx);
            assert_eq!(old.try_emit(()), Err(crate::EventError::Closed));
            let original = tree
                .scopes
                .values()
                .find_map(|scope| scope.popup.as_ref())
                .unwrap()
                .event_dismiss
                .as_ref()
                .unwrap()
                .clone();
            tree.render(popup(5), cx);
            original
                .try_emit(crate::PopupDismissReason::Escape)
                .unwrap();
            assert_eq!(calls.get(), 5);
            tree.render(Popup::centered().child(div()), cx);
            assert_eq!(
                original.try_emit(crate::PopupDismissReason::Escape),
                Err(crate::EventError::Closed)
            );
        });
    }

    #[test]
    fn event_candidates_roll_back_in_dirty_batches_and_lazy_fallbacks() {
        use crate::{
            Component, EventHandler, FocusScope, LayoutEngine, LazyViewport, Rect, Signal,
            SignalStore, Size, View, ViewportContent, ViewportSlot,
        };
        #[derive(Clone, PartialEq, crate::Component)]
        struct Receiver {
            #[ui(events)]
            action: EventHandler<()>,
            handles: Rc<RefCell<Vec<EventHandler<()>>>>,
        }
        impl Component for Receiver {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                self.handles.borrow_mut().push(self.action.clone());
                div()
            }
        }
        with_cx(|cx| {
            let store = SignalStore::shared();
            cx.attach_signals(store.clone());
            let revision = Signal::new(&store, Id::str("event-batch-revision"), || 0);
            let rejected = Signal::new(&store, Id::str("event-batch-rejected"), || false);
            let calls = Rc::new(RefCell::new(Vec::new()));
            let handles = Rc::new(RefCell::new(Vec::new()));
            let page = div().children(["left", "right"].map(|key| {
                let revision = revision.clone();
                let rejected = rejected.clone();
                let calls = calls.clone();
                let handles = handles.clone();
                View::reactive(move |_| -> View {
                    let value = revision.get();
                    let rejected = rejected.get();
                    let calls = calls.clone();
                    let receiver = Receiver {
                        action: EventHandler::new(move |_| calls.borrow_mut().push((key, value))),
                        handles: handles.clone(),
                    };
                    let output = FocusScope::new().child(receiver);
                    if rejected {
                        output.child(crate::tree::element::span("rejected")).into()
                    } else {
                        output.into()
                    }
                })
                .key(key)
            }));
            let mut tree = Reconciler::new();
            tree.render(page, cx);
            let old = handles.borrow().clone();
            revision.set(1);
            rejected.set(true);
            assert_eq!(
                tree.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            for handle in &old {
                handle.try_emit(()).unwrap();
            }
            assert_eq!(*calls.borrow(), [("left", 0), ("right", 0)]);
            rejected.set(false);
            assert_eq!(tree.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            for handle in &old {
                handle.try_emit(()).unwrap();
            }
            assert_eq!(&calls.borrow()[2..], [("left", 1), ("right", 1)]);
            drop(tree);
            assert!(
                old.iter()
                    .all(|handle| handle.try_emit(()) == Err(crate::EventError::Closed))
            );
        });
        with_cx(|cx| {
            let handles = Rc::new(RefCell::new(Vec::new()));
            let captured = handles.clone();
            let attempts = Rc::new(std::cell::Cell::new(0));
            let observed = attempts.clone();
            let viewport =
                LazyViewport::new((), move |_: &(), snapshot: &crate::ViewportSnapshot| {
                    observed.set(observed.get() + 1);
                    let receiver = Receiver {
                        action: EventHandler::new(|_| {}),
                        handles: captured.clone(),
                    };
                    let output = FocusScope::new().child(receiver);
                    let output: View = if observed.get() == 1 {
                        output.into()
                    } else {
                        output.child(crate::tree::element::span("rejected")).into()
                    };
                    Ok(ViewportContent {
                        extent: snapshot.size,
                        slots: vec![ViewportSlot {
                            identity: Id::str("row"),
                            rectangle: Rect::new(0.0, 0.0, 100.0, 40.0),
                            content: output.into(),
                        }],
                    })
                })
                .width(100.0)
                .height(40.0);
            let mut tree = Reconciler::new();
            tree.render(viewport, cx);
            let root = tree.root().unwrap();
            let mut engine = crate::layout::taffy::TaffyLayout::new(
                crate::layout::engine::MonospaceMeasure::default(),
            );
            engine.solve(
                &mut tree,
                root,
                crate::Constraints::loose(Size::new(100.0, 40.0)),
            );
            assert_eq!(tree.realize_viewports(cx, 1.0, &[]), Ok(true));
            let old = handles.borrow()[0].clone();
            old.try_emit(()).unwrap();
            engine.solve(
                &mut tree,
                root,
                crate::Constraints::loose(Size::new(100.0, 40.0)),
            );
            assert_eq!(tree.realize_viewports(cx, 2.0, &[]), Ok(true));
            assert_eq!(attempts.get(), 2);
            assert_eq!(
                old.try_emit(()),
                Err(crate::EventError::Closed),
                "failed lazy content is replaced by an empty fallback"
            );
            assert_eq!(
                handles.borrow().len(),
                1,
                "event-only candidate skips view before the receiver fails"
            );
        });
    }

    #[test]
    fn event_reuse_commits_latest_behavior_and_rejects_failed_updates() {
        use crate::{Component, EventError, EventHandler, Signal, SignalStore, View};
        use std::cell::Cell;
        #[derive(Clone, PartialEq, crate::Component)]
        struct Receiver {
            #[ui(root)]
            root: crate::RootAttributes,
            #[ui(events)]
            action: Option<EventHandler<()>>,
            tick: Signal<usize>,
            runs: Rc<Cell<usize>>,
            handles: Rc<RefCell<Vec<EventHandler<()>>>>,
        }
        impl Component for Receiver {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                self.runs.set(self.runs.get() + 1);
                let tick = self.tick.get();
                let mut root = crate::div().child(crate::text(tick.to_string()));
                if let Some(action) = &self.action {
                    self.handles.borrow_mut().push(action.clone());
                    let action = action.clone();
                    root = root.on_click(move || action.emit(()));
                }
                root
            }
        }
        let store = SignalStore::shared();
        let tick = Signal::new(&store, Id::str("event-tick"), || 0);
        let runs = Rc::new(Cell::new(0));
        let handles = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let recipe = |value| {
            Receiver {
                root: crate::RootAttributes::default(),
                action: Some(EventHandler::new({
                    let calls = calls.clone();
                    move |_| calls.borrow_mut().push(value)
                })),
                tick: tick.clone(),
                runs: runs.clone(),
                handles: handles.clone(),
            }
            .class("event-receiver")
        };
        let mut reconciler = Reconciler::new();
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            reconciler.render(recipe(1), cx);
            let old = handles.borrow()[0].clone();
            old.try_emit(()).unwrap();
            reconciler.render(recipe(2), cx);
            assert_eq!(
                runs.get(),
                1,
                "new event captures alone must not execute view"
            );
            old.try_emit(()).unwrap();
            assert_eq!(*calls.borrow(), [1, 2]);
            tick.set(1);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            handles.borrow().last().unwrap().try_emit(()).unwrap();
            assert_eq!(
                *calls.borrow(),
                [1, 2, 2],
                "local rebuild must retain the new binding"
            );
            reconciler.render(
                crate::view::test_group([recipe(3).into(), crate::div().into()]),
                cx,
            );
            old.try_emit(()).unwrap();
            assert_eq!(
                *calls.borrow(),
                [1, 2, 2, 2],
                "rejected full output cannot publish a callback"
            );
            let source = recipe(4);
            reconciler.render(source, cx);
            old.try_emit(()).unwrap();
            assert_eq!(calls.borrow().last(), Some(&4));
            let mut absent = Receiver {
                root: crate::RootAttributes::default(),
                action: None,
                tick: tick.clone(),
                runs: runs.clone(),
                handles: handles.clone(),
            }
            .class("event-receiver");
            reconciler.render(absent.clone(), cx);
            assert_eq!(
                old.try_emit(()),
                Err(EventError::Closed),
                "removing the capability closes the old endpoint"
            );
            absent = absent.disabled(true);
            let before = runs.get();
            reconciler.render(absent, cx);
            assert_eq!(runs.get(), before + 1, "disabled is a view dependency");
            reconciler.render(crate::div(), cx);
            assert_eq!(old.try_emit(()), Err(EventError::Closed));
            reconciler.render(recipe(5), cx);
            assert_eq!(
                old.try_emit(()),
                Err(EventError::Closed),
                "a replacement cannot revive a retired endpoint"
            );
        });
    }
    #[test]
    fn rebuilding_a_provider_parent_reuses_children_until_context_changes() {
        use crate::view::{Provider, ThemePreference};
        use crate::{Component, Signal, SignalStore, View};
        use std::cell::Cell;

        #[derive(PartialEq, crate::Component)]
        struct Child {
            runs: Rc<Cell<usize>>,
            read_theme: bool,
        }

        impl Component for Child {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                self.runs.set(self.runs.get() + 1);
                if self.read_theme {
                    View::text(format!("{:?}", cx.theme()))
                } else {
                    View::text(cx.context::<u32>().copied().unwrap_or_default().to_string())
                }
            }
        }

        let store = SignalStore::shared();
        let root_value = Signal::new(&store, Id::str("provider-parent"), || 0);
        let theme = Signal::new(&store, Id::str("provider-theme"), || ThemePreference::Light);
        let clean_runs = Rc::new(Cell::new(0));
        let themed_runs = Rc::new(Cell::new(0));
        let mut reconciler = Reconciler::new();
        let outer = |value| {
            let mut properties = crate::env::Props::new();
            properties.set(value);
            Provider::new(crate::env::Env::with_props(None, (), properties))
        };
        let context = outer(1_u32);
        let build = |context: &Provider, theme: &Signal<ThemePreference>| {
            let value = root_value.get();
            View::provide(
                context.clone(),
                View::column()
                    .child(View::text(value.to_string()))
                    .child(View::provide(
                        Provider::theme(theme.clone()),
                        View::column()
                            .child(Child {
                                runs: Rc::clone(&clean_runs),
                                read_theme: false,
                            })
                            .child(Child {
                                runs: Rc::clone(&themed_runs),
                                read_theme: true,
                            }),
                    )),
            )
        };
        with_cx(|cx| {
            cx.attach_signals(Rc::clone(&store));
            reconciler.prepare_build(cx);
            reconciler.render(build(&context, &theme), cx);
            assert_eq!((clean_runs.get(), themed_runs.get()), (1, 1));

            root_value.set(1);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            reconciler.render(build(&context, &theme), cx);
            assert_eq!(
                (clean_runs.get(), themed_runs.get()),
                (1, 1),
                "an unrelated root read must not invalidate unchanged provider children"
            );

            theme.set(ThemePreference::Dark);
            reconciler.render(build(&context, &theme), cx);
            assert_eq!((clean_runs.get(), themed_runs.get()), (1, 2));

            let other_store = SignalStore::shared();
            let replacement = Signal::new(&other_store, theme.id(), || ThemePreference::Light);
            reconciler.render(build(&context, &replacement), cx);
            assert_eq!(
                themed_runs.get(),
                3,
                "equal signal ids from different stores must replace the context"
            );
            let root = reconciler.root().unwrap();
            let provider_root = reconciler.node(root).unwrap().children[1];
            let reader = reconciler.node(provider_root).unwrap().children[1];
            assert_eq!(body(reconciler.node(reader).unwrap()), "Some(Light)");

            let next_context = outer(2_u32);
            reconciler.render(build(&next_context, &replacement), cx);
            assert_eq!(
                (clean_runs.get(), themed_runs.get()),
                (3, 4),
                "an outer context replacement invalidates the nested provider's children"
            );
            let reader = reconciler.node(provider_root).unwrap().children[0];
            assert_eq!(body(reconciler.node(reader).unwrap()), "2");

            reconciler.invalidate_build();
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            reconciler.render(build(&next_context, &replacement), cx);
            assert_eq!(
                (clean_runs.get(), themed_runs.get()),
                (4, 5),
                "explicit invalidation still refreshes every component recipe"
            );
        });
    }

    #[test]
    fn reactive_replacements_commit_captures_and_preserve_shared_recipes() {
        use crate::view::{View, test_child_group};
        use crate::{Signal, SignalStore};

        fn recipe(
            captured: i32,
            value: Signal<i32>,
            calls: Rc<std::cell::Cell<usize>>,
            invalid: bool,
        ) -> impl Into<View> + Clone {
            View::reactive(move |_| -> View {
                calls.set(calls.get() + 1);
                let output = text(format!("{captured}:{}", value.get()));
                if invalid {
                    div()
                        .child(test_child_group([
                            output.into(),
                            crate::tree::element::span("invalid").into(),
                        ]))
                        .into()
                } else {
                    output.into()
                }
            })
            .key("recipe")
        }

        with_cx(|cx| {
            let signals = SignalStore::shared();
            cx.attach_signals(signals.clone());
            let value = Signal::new(&signals, Id::str("recipe-value"), || 0);
            let calls = Rc::new(std::cell::Cell::new(0));
            let mut tree = Reconciler::new();
            let shared = recipe(11, value.clone(), calls.clone(), false);
            tree.render(shared.clone(), cx);
            let root = tree.root().unwrap();
            tree.render(shared, cx);
            assert_eq!(
                calls.get(),
                1,
                "conversion preserves shared recipe identity"
            );
            tree.render(recipe(29, value.clone(), calls.clone(), false), cx);
            assert_eq!(tree.root(), Some(root));
            assert_eq!(body(tree.node(root).unwrap()), "29:0");
            value.set(1);
            assert_eq!(tree.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(body(tree.node(root).unwrap()), "29:1");
            tree.render(recipe(41, value.clone(), calls.clone(), true), cx);
            assert_eq!(body(tree.node(root).unwrap()), "29:1");
            assert_eq!(
                tree.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            let retained = tree.scopes[&tree.component_scopes(root)[0]]
                .instance
                .as_ref()
                .unwrap()
                .rebuild()
                .unwrap();
            value.set(2);
            tree.render(retained, cx);
            assert_eq!(body(tree.node(root).unwrap()), "29:2");
        });
    }

    #[test]
    fn shared_signal_updates_survive_another_trees_build() {
        use crate::view::View;

        let store = crate::SignalStore::shared();
        let value = crate::Signal::new(&store, Id::str("shared"), || 0);
        let mut first = Reconciler::new();
        let mut second = Reconciler::new();
        let mut unused = Reconciler::new();
        let reads = Rc::new(RefCell::new(Vec::new()));
        let reader = || {
            let value = value.clone();
            let reads = reads.clone();
            View::reactive(move |_| {
                reads.borrow_mut().push(value.get());
                View::text("reader")
            })
        };
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            first.render(reader(), cx);
            second.render(reader(), cx);
            unused.render(div(), cx);
            value.set(1);
            assert_eq!(second.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            value.set(2);
            assert_eq!(first.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(second.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(
                unused.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded
            );
            assert_eq!(*reads.borrow(), [0, 0, 1, 2, 2]);

            value.set(3);
            assert_eq!(first.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(second.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(*reads.borrow(), [0, 0, 1, 2, 2, 3, 3]);
            first.render(div(), cx);
            value.set(4);
            assert_eq!(
                first.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded
            );
            assert_eq!(second.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            drop(first);
            value.set(5);
            assert_eq!(second.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            let mut reopened = Reconciler::new();
            reopened.render(reader(), cx);
            value.set(6);
            assert_eq!(reopened.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(second.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            reopened.prepare_build(cx);
            cx.invalidate_build();
            assert!(reopened.has_pending_build());
            assert!(!second.has_pending_build());
            assert_eq!(
                reopened.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            assert!(
                reopened.has_pending_build(),
                "declined work remains pending until a full build"
            );
            assert_eq!(
                reopened.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            reopened.render(reader(), cx);
            let replacement = crate::SignalStore::shared();
            cx.attach_signals(replacement);
            reopened.render(div(), cx);
            value.set(7);
            assert!(!reopened.has_pending_build());
            assert!(second.has_pending_build());
            assert!(!unused.has_pending_build());
            store.borrow_mut().clear();
            assert!(
                unused.has_pending_build(),
                "explicit reset invalidates all attached trees"
            );
        });
    }

    #[test]
    fn tree_local_cells_and_nested_root_observers_keep_their_owners() {
        use crate::view::View;

        #[derive(PartialEq)]
        struct MountWrite(crate::Signal<i32>);
        impl crate::ComponentDefinition for MountWrite {}
        impl crate::Component for MountWrite {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                div()
            }
            fn on_mount(&self, _: &mut Cx<'_>) {
                self.0.set(2);
            }
        }

        #[derive(PartialEq)]
        struct LifecycleRead(crate::Signal<i32>);
        impl crate::ComponentDefinition for LifecycleRead {}
        impl crate::Component for LifecycleRead {
            fn view(&self, _: &mut Cx<'_>) -> impl Into<View> {
                div()
            }
            fn on_mount(&self, _: &mut Cx<'_>) {
                let _ = self.0.get();
            }
            fn on_unmount(&self, _: &mut Cx<'_>) {
                let _ = self.0.get();
            }
        }

        let store = crate::SignalStore::shared();
        let outer_value = crate::Signal::new(&store, Id::str("outer"), || 0);
        let inner_value = crate::Signal::new(&store, Id::str("inner"), || 0);
        let mut outer = Reconciler::new();
        let mut inner = Reconciler::new();
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            outer.prepare_build(cx);
            let path = cx.scope();
            let state = cx.state("local", || 1);
            let signal = cx.use_signal(Id::str("local"), || 2);
            let memo = cx.memo("local", || 3);
            let original_tree = outer.signals.borrow().as_ref().unwrap().tree();
            assert_eq!(outer_value.get(), 0);
            with_cx(|nested| {
                nested.attach_signals(store.clone());
                inner.prepare_build(nested);
                assert_eq!(nested.scope(), path);
                assert_eq!(nested.state("local", || 11).get(), 11);
                assert_eq!(nested.use_signal(Id::str("local"), || 12).get(), 12);
                assert_eq!(nested.memo("local", || 13).get(), 13);
                assert_eq!(inner_value.get(), 0);
                inner.render(View::text("inner"), nested);
            });
            let mut borrowed = cx.reborrow();
            assert_eq!(borrowed.state("local", || 21).get(), state.get());
            assert_eq!(
                borrowed.use_signal(Id::str("local"), || 22).id(),
                signal.id()
            );
            assert_eq!(borrowed.memo("local", || 23).get(), memo.get());
            drop(borrowed);
            assert_eq!(outer_value.get(), 0);
            outer.render(View::text("outer"), cx);
            inner_value.set(1);
            assert!(!outer.has_pending_build());
            assert!(inner.has_pending_build());
            assert_eq!(
                inner.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            inner.render(View::text("no longer reads"), cx);
            outer_value.set(1);
            assert!(outer.has_pending_build());
            assert!(!inner.has_pending_build());
            assert_eq!(
                outer.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            outer.render(View::text("outer"), cx);
            assert!(!outer.has_pending_build());
            outer.prepare_build(cx);
            assert_eq!(cx.state("local", || 31).get(), 1);
            assert_eq!(cx.use_signal(Id::str("local"), || 32).get(), 2);
            assert_eq!(cx.memo("local", || 3).get(), 3);
            let _ = outer_value.get();
            outer.render(MountWrite(outer_value.clone()), cx);
            assert!(
                outer.has_pending_build(),
                "a mount write after a root read stays pending"
            );
            assert_eq!(
                outer.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            let _ = outer_value.get();
            outer.render(MountWrite(outer_value.clone()), cx);
            assert!(!outer.has_pending_build());
            outer.prepare_build(cx);
            let _ = outer_value.get();
            let mut borrowed = cx.reborrow();
            inner.prepare_build(&mut borrowed);
            let _ = inner_value.get();
            inner.render(View::text("nested borrowed"), &mut borrowed);
            drop(borrowed);
            outer.render(View::text("outer"), cx);
            inner_value.set(2);
            assert!(
                !outer.has_pending_build(),
                "nested tree reads must not leak through a reborrowed recorder"
            );
            assert!(inner.has_pending_build());
            assert_eq!(
                inner.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            inner.render(div(), cx);
            outer_value.set(3);
            assert!(
                outer.has_pending_build(),
                "nested consumption must not erase the outer root's earlier reads"
            );
            assert_eq!(
                outer.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            outer.render(div(), cx);
            outer.prepare_build(cx);
            let mut borrowed = cx.reborrow();
            inner.prepare_build(&mut borrowed);
            inner.render(LifecycleRead(inner_value.clone()), &mut borrowed);
            inner.render(div(), &mut borrowed);
            inner.advance_paint(&mut borrowed);
            drop(borrowed);
            outer.render(div(), cx);
            inner_value.set(3);
            assert!(
                !outer.has_pending_build(),
                "nested lifecycle reads do not subscribe the outer root"
            );
            assert!(!inner.has_pending_build());
            outer.prepare_build(cx);
            assert_eq!(cx.state("local", || 41).get(), 1);
            let replacement = crate::SignalStore::shared();
            cx.attach_signals(replacement);
            assert_eq!(
                outer.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            assert_eq!(cx.state("local", || 41).get(), 41);
            outer.render(div(), cx);
            outer_value.set(4);
            assert!(!outer.has_pending_build());
            assert_ne!(
                outer.signals.borrow().as_ref().unwrap().tree(),
                original_tree
            );
        });
        assert!(!store.borrow().changed());
    }

    #[test]
    fn style_subscriptions_follow_live_trees_and_survive_inner_rebuilds() {
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::view::{Provider, View};

        struct Reader(crate::Signal<bool>);
        impl StyleResolver for Reader {
            fn style(&self, input: StyleInput<'_>, _: &mut StyleSink) -> Rc<dyn std::any::Any> {
                if let Some(signal) = input
                    .env
                    .and_then(|env| env.property::<crate::Signal<bool>>())
                {
                    input.reads.push(signal.stamp());
                }
                if input.inputs.read::<i32>(input.input_reads) == Some(5) && self.0.peek() {
                    self.0.set(false);
                }
                Rc::new(())
            }
        }

        let store = crate::SignalStore::shared();
        let provider = crate::Signal::new(&store, Id::str("provider"), || false);
        let record_provider = crate::Signal::new(&store, Id::str("record-provider"), || false);
        let state = crate::Signal::new(&store, Id::str("state"), || false);
        let input = crate::Signal::new(&store, Id::str("input"), || 0);
        let rebuild = crate::Signal::new(&store, Id::str("rebuild"), || 0);
        let mut first = Reconciler::new();
        let mut second = Reconciler::new();
        let mut declaration = Reconciler::new();
        let view = || {
            let rebuild = rebuild.clone();
            let state = state.clone();
            let input = input.clone();
            let mut props = crate::env::Props::new();
            props.set(record_provider.clone());
            View::provide(
                Provider::new(crate::env::Env::with_props(None, (), props))
                    .with_invalidates([provider.id()]),
                View::reactive(move |_| {
                    let _ = rebuild.get();
                    div()
                        .child(View::text("child"))
                        .checked_signal(state.clone())
                        .style_signal(input.clone())
                }),
            )
        };
        let retained_declaration = view();
        provider.set(true);
        state.set(true);
        input.set(1);
        assert!(
            !store.borrow().changed(),
            "unmounted declarations do not subscribe"
        );
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            cx.attach_style_resolver(Some(Rc::new(Reader(state.clone()))), None);
            first.render(retained_declaration.clone(), cx);
            second.render(view(), cx);
            declaration.prepare_build(cx);
            let _ = state.get();
            declaration.render(div(), cx);
            state.set(false);
            assert!(first.has_pending_style());
            assert!(second.has_pending_style());
            assert!(declaration.has_pending_build());
            assert!(!declaration.has_pending_style());
            assert_eq!(
                first.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded
            );
            first.restyle(cx);
            assert!(second.has_pending_style());
            assert!(declaration.has_pending_build());
            second.restyle(cx);
            assert_eq!(
                declaration.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            declaration.render(div(), cx);
            rebuild.set(1);
            assert_eq!(first.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(second.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            provider.set(false);
            assert!(
                first.has_pending_style(),
                "transparent provider bindings survive inner root replacement"
            );
            assert!(second.has_pending_style());
            first.restyle(cx);
            second.restyle(cx);
            record_provider.set(true);
            assert!(
                first.has_pending_style(),
                "resolved root/provider stamps are tree-owned sources too"
            );
            assert!(second.has_pending_style());
            first.restyle(cx);
            assert!(second.has_pending_style());
            second.restyle(cx);
            input.set(2);
            assert!(first.has_pending_style());
            assert!(second.has_pending_style());
            first.restyle(cx);
            second.restyle(cx);
            state.set(true);
            input.set(5);
            first.restyle(cx);
            assert!(
                first.has_pending_style(),
                "a write during resolution is not acknowledged by the ongoing pass"
            );
            assert!(second.has_pending_style());
            first.restyle(cx);
            assert!(!first.has_pending_style());
            second.restyle(cx);
            first.render(div(), cx);
            state.set(true);
            provider.set(true);
            input.set(3);
            record_provider.set(false);
            assert!(
                !first.has_pending_build(),
                "logical removal releases styles even while declarations remain cloned"
            );
            assert!(second.has_pending_style());
            drop(second);
            state.set(false);
            provider.set(false);
            input.set(4);
            record_provider.set(true);
            assert!(!store.borrow().changed());
        });
    }

    #[test]
    fn a_signal_write_rebuilds_only_the_leaf_that_read_it() {
        use crate::reactive::signal::{Signal, SignalStore};
        use crate::view::View;

        struct Host {
            count: Signal<i32>,
            log: Rc<RefCell<Vec<&'static str>>>,
        }

        test_declaration!(Host);
        impl Host {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                self.log.borrow_mut().push("host");
                let root = div().declare(cx, tree);
                let count = self.count;
                let log = Rc::clone(&self.log);
                let leaf = View::reactive(move |_cx| {
                    log.borrow_mut().push("leaf");
                    View::text(format!("{}", count.get()))
                })
                .key("counter-label");
                let leaf = BuildSession::new(cx, tree).build_at(leaf.into(), 0);
                tree.child_region(root, leaf);
                root
            }
        }

        let log = Rc::new(RefCell::new(Vec::new()));
        let store = SignalStore::shared();
        let count = Signal::new(&store, Id::str("leaf-count"), || 0i32);
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            let mut reconciler = Reconciler::new();
            let host = || Host {
                count: count.clone(),
                log: Rc::clone(&log),
            };

            reconciler.render(host(), cx);
            assert_eq!(*log.borrow(), ["host", "leaf"]);

            count.set(1);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::Rebuilt,
                "the write reached a scope that can rebuild itself"
            );
            assert_eq!(
                *log.borrow(),
                ["host", "leaf", "leaf"],
                "the leaf ran again; the host that declared it did not"
            );

            // The rebuilt leaf is still subscribed, so the next write reaches it too.
            count.set(2);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(*log.borrow(), ["host", "leaf", "leaf", "leaf"]);
        });
    }

    /// A provider write names the records that read that cell, not the window.
    #[test]
    fn a_provider_write_restyles_only_its_readers() {
        use crate::reactive::signal::{Signal, SignalStore};
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{Provider, ThemePreference, View};
        use std::cell::Cell;

        struct ThemeReader(Rc<Cell<usize>>);
        impl StyleResolver for ThemeReader {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                _sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                if let Some(signal) = input
                    .env
                    .and_then(|env| env.property::<crate::Signal<ThemePreference>>())
                {
                    input.reads.push(signal.stamp());
                    let _ = signal.peek();
                    self.0.set(self.0.get() + 1);
                }
                Rc::new(())
            }
        }

        let store = SignalStore::shared();
        let theme = Signal::new(&store, Id::str("theme"), || ThemePreference::Light);
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            let reads = Rc::new(Cell::new(0));
            cx.attach_style_resolver(Some(Rc::new(ThemeReader(Rc::clone(&reads)))), None);
            let mut reconciler = Reconciler::new();
            let build = || {
                View::from(
                    View::row()
                        .child(View::text("outside"))
                        .child(View::provide(
                            Provider::theme(theme.clone()),
                            View::text("inside"),
                        )),
                )
            };

            reconciler.render(build(), cx);
            assert_eq!(reads.get(), 1, "one element sees the provider");

            theme.set(ThemePreference::Dark);
            assert!(
                reconciler.has_pending_style(),
                "a provider write requests a frame that only styles"
            );
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded,
                "no scope reads the provider, so nothing re-declares"
            );
            assert!(reconciler.restyle(cx), "the frame owes one style pass");
            assert_eq!(
                reads.get(),
                2,
                "the write restyled the reader and nothing outside it"
            );
            assert!(
                !reconciler.has_pending_style(),
                "the pass consumed the request"
            );
        });
    }

    /// A provider value is read by the style pass, not by the tree: writing the
    /// provider's signal re-resolves styles and runs no component.
    #[test]
    fn a_provider_write_resolves_styles_without_running_a_scope() {
        use crate::reactive::signal::{Signal, SignalStore};
        use crate::style::StyleResolver;
        use crate::view::{Component, Provider, ThemePreference, View};
        use std::cell::Cell;

        struct Ledger(Rc<Cell<usize>>);

        impl StyleResolver for Ledger {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                _sink: &mut crate::style::StyleSink,
            ) -> std::rc::Rc<dyn std::any::Any> {
                self.0.set(self.0.get() + 1);
                // Read the provider like the real resolver does: a stamp makes the
                // write name this element on the next pass.
                if let Some(signal) = input
                    .env
                    .and_then(|env| env.property::<crate::Signal<ThemePreference>>())
                {
                    input.reads.push(signal.stamp());
                    let _ = signal.peek();
                }
                std::rc::Rc::new(())
            }
        }

        struct Tinted {
            log: Rc<RefCell<Vec<&'static str>>>,
        }

        impl PartialEq for Tinted {
            fn eq(&self, other: &Self) -> bool {
                Rc::ptr_eq(&self.log, &other.log)
            }
        }

        impl crate::view::ComponentDefinition for Tinted {}
        impl Component for Tinted {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                self.log.borrow_mut().push("leaf");
                View::text("tinted")
            }
        }

        struct Host {
            theme: Signal<ThemePreference>,
            log: Rc<RefCell<Vec<&'static str>>>,
        }

        test_declaration!(Host);
        impl Host {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                self.log.borrow_mut().push("host");
                let root = div().declare(cx, tree);
                let inside = View::provide(
                    Provider::theme(self.theme),
                    Tinted {
                        log: Rc::clone(&self.log),
                    },
                );
                let inside = BuildSession::new(cx, tree).build_at(inside.into(), 0);
                tree.child_region(root, inside);
                root
            }
        }

        let log = Rc::new(RefCell::new(Vec::new()));
        let resolves = Rc::new(Cell::new(0));
        let store = SignalStore::shared();
        let theme = Signal::new(&store, Id::str("theme"), || ThemePreference::Light);
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            cx.attach_style_resolver(Some(Rc::new(Ledger(Rc::clone(&resolves)))), None);
            let mut reconciler = Reconciler::new();
            let host = || Host {
                theme: theme.clone(),
                log: Rc::clone(&log),
            };

            reconciler.render(host(), cx);
            assert_eq!(*log.borrow(), ["host", "leaf"]);
            let first_pass = resolves.get();
            assert!(first_pass > 0, "the resolver ran on the first build");

            theme.set(ThemePreference::Dark);
            assert!(
                reconciler.has_pending_style(),
                "the provider is a style source, so the store flags the write"
            );
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded,
                "no component read the provider, so none may run"
            );
            assert!(reconciler.restyle(cx), "the frame owes one style pass");
            assert_eq!(
                *log.borrow(),
                ["host", "leaf"],
                "a provider value moved only what the style pass reads"
            );
            assert!(
                resolves.get() > first_pass,
                "the style pass ran again for the new value"
            );
        });
    }

    /// A routing move is a queue of the scopes that read routing, not a window render: a
    /// component that asked about hover re-declares in place, and a neighbour that asked
    /// about nothing is not built at all.
    #[test]
    fn a_routing_move_rebuilds_only_the_scopes_that_read_it() {
        use crate::cx::Routing;
        use crate::reactive::signal::SignalStore;
        use crate::view::{Component, View};

        struct Hovers {
            log: Rc<RefCell<Vec<bool>>>,
        }

        impl PartialEq for Hovers {
            fn eq(&self, other: &Self) -> bool {
                Rc::ptr_eq(&self.log, &other.log)
            }
        }

        impl crate::view::ComponentDefinition for Hovers {}
        impl Component for Hovers {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let over = cx.hovered_in_component();
                self.log.borrow_mut().push(over);
                View::text("hover")
            }
        }

        struct Still {
            log: Rc<RefCell<Vec<&'static str>>>,
        }

        impl PartialEq for Still {
            fn eq(&self, other: &Self) -> bool {
                Rc::ptr_eq(&self.log, &other.log)
            }
        }

        impl crate::view::ComponentDefinition for Still {}
        impl Component for Still {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                self.log.borrow_mut().push("still");
                View::text("still")
            }
        }

        with_cx(|cx| {
            cx.attach_signals(SignalStore::shared());
            let hovered = Rc::new(RefCell::new(Vec::new()));
            let still = Rc::new(RefCell::new(Vec::new()));
            let mut reconciler = Reconciler::new();
            let build = || {
                View::from(
                    View::row()
                        .child(View::from(Hovers {
                            log: Rc::clone(&hovered),
                        }))
                        .child(View::from(Still {
                            log: Rc::clone(&still),
                        })),
                )
            };
            reconciler.render(build(), cx);
            assert_eq!(*hovered.borrow(), [false]);

            let root = reconciler.root().expect("root");
            let node = reconciler.node(root).expect("root").children[0];
            let route = reconciler.node(node).expect("hovered").route;
            let scope = reconciler.component_scopes(node)[0];
            cx.route(Routing {
                hovered: Some(route),
                hovered_scopes: vec![scope],
                ..Routing::default()
            });

            reconciler.invalidate_changed_dependencies(cx);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::Rebuilt,
                "the scope that read hover answers the move itself"
            );
            assert_eq!(
                *hovered.borrow(),
                [false, true],
                "the reader declares again with the new answer"
            );
            assert_eq!(
                *still.borrow(),
                ["still"],
                "a component that read no routing is neither rebuilt nor run"
            );
            // The re-declared scope recorded the new answer, so the same routing asks
            // for no second frame; a stale record would loop the frame.
            reconciler.invalidate_changed_dependencies(cx);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded,
                "the move is settled"
            );
        });
    }

    #[test]
    fn a_styled_component_keeps_its_wrapper_when_rebuilt() {
        use crate::reactive::signal::SignalStore;
        use crate::view::{Component, View};
        #[derive(PartialEq)]
        struct Body(crate::Signal<bool>);
        impl crate::view::ComponentDefinition for Body {}
        impl Component for Body {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let _ = cx;
                View::text(if self.0.get() { "on" } else { "off" })
                    .class("inner")
                    .role(crate::view::Role::LABEL)
                    .width(80.0)
                    .checked(true)
                    .disabled(true)
                    .style_input(7u32)
            }
        }
        #[derive(PartialEq, crate::Component)]
        struct Outer {
            #[ui(root)]
            root: crate::RootAttributes,
            state: crate::Signal<bool>,
            revision: crate::Signal<u32>,
        }
        impl Component for Outer {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                let _ = self.revision.get();
                Body(self.state.clone())
            }
        }
        with_cx(|cx| {
            cx.attach_signals(SignalStore::shared());
            let state = crate::Signal::new(cx.signals().unwrap(), Id::str("body"), || false);
            let revision = crate::Signal::new(cx.signals().unwrap(), Id::str("outer"), || 0u32);
            let build = |class| {
                Outer {
                    root: crate::RootAttributes::new(),
                    state: state.clone(),
                    revision: revision.clone(),
                }
                .class(class)
                .background(crate::foundation::geom::Color::rgb(0.2, 0.3, 0.4))
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build("first"), cx);
            let root = reconciler.root().unwrap();
            let before = reconciler.node(root).unwrap();
            let style = before.style.clone();
            let decl = before.decl.clone();
            let facts = style.as_ref().unwrap();
            assert!(facts.classes.contains(&crate::view::Class::str("inner")));
            assert!(facts.classes.contains(&crate::view::Class::str("first")));
            assert_eq!(facts.role, Some(crate::view::Role::LABEL));
            assert_eq!(
                before.element.inline_layout.size_class.width,
                crate::layout::AxisSize::fixed(80.0)
            );
            assert_eq!(reconciler.render_with_stats(build("first"), cx).skipped, 1);
            let input = crate::Signal::new(cx.signals().unwrap(), Id::str("input"), || 19u64);
            let wrapped = build("first").style_signal(input.clone());
            reconciler.render(wrapped, cx);
            state.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            let after = reconciler.node(root).unwrap();
            assert_eq!((&after.style, &after.decl), (&style, &decl));
            assert_eq!(after.inputs.read::<u32>(&mut Vec::new()), Some(7));
            assert_eq!(after.inputs.read::<u64>(&mut Vec::new()), Some(19));
            reconciler.render(build("second"), cx);
            assert_ne!(reconciler.node(root).unwrap().style, style);
            assert_eq!(
                reconciler
                    .node(root)
                    .unwrap()
                    .inputs
                    .read::<u64>(&mut Vec::new()),
                None
            );
            reconciler.render(
                build("second").width(0.0).checked(false).disabled(false),
                cx,
            );
            let overridden = reconciler.node(root).unwrap();
            assert_eq!(
                overridden.element.inline_layout.size_class.width,
                crate::layout::AxisSize::fixed(0.0)
            );
            assert!(
                !overridden
                    .style
                    .as_ref()
                    .unwrap()
                    .states
                    .contains(crate::view::ControlState::CHECKED)
            );
            assert!(!overridden.element.interaction.disabled);
            state.set(false);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            let rebuilt = reconciler.node(root).unwrap();
            assert_eq!(
                rebuilt.element.inline_layout.size_class.width,
                crate::layout::AxisSize::fixed(0.0)
            );
            assert!(
                !rebuilt
                    .style
                    .as_ref()
                    .unwrap()
                    .states
                    .contains(crate::view::ControlState::CHECKED)
            );
            assert!(!rebuilt.element.interaction.disabled);
            reconciler.render(build("second"), cx);
            let restored = reconciler.node(root).unwrap();
            assert_eq!(
                restored.element.inline_layout.size_class.width,
                crate::layout::AxisSize::fixed(80.0)
            );
            assert!(
                restored
                    .style
                    .as_ref()
                    .unwrap()
                    .states
                    .contains(crate::view::ControlState::CHECKED)
            );
            assert!(restored.element.interaction.disabled);
            let style = restored.style.clone();
            let decl = restored.decl.clone();
            for value in 1..=3 {
                revision.set(value);
                assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
                assert_eq!(reconciler.root(), Some(root));
                let rebuilt = reconciler.node(root).unwrap();
                assert_eq!((&rebuilt.style, &rebuilt.decl), (&style, &decl));
                assert_eq!(reconciler.render_with_stats(build("second"), cx).skipped, 1);
            }
        });
    }

    #[test]
    fn a_component_replays_its_supplied_children_on_a_local_rebuild() {
        use crate::reactive::signal::SignalStore;
        use crate::view::{Component, View};
        #[derive(PartialEq, crate::Component)]
        struct Body {
            #[ui(children)]
            inputs: crate::ComponentInputs,
            state: crate::Signal<bool>,
        }
        impl Component for Body {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                let state = self.state.clone();
                View::reactive(move |cx| {
                    View::row()
                        .child(View::text(if state.get() { "on" } else { "off" }))
                        .child(cx.children())
                })
            }
        }
        with_cx(|cx| {
            cx.attach_signals(SignalStore::shared());
            let state = crate::Signal::new(cx.signals().unwrap(), Id::str("extra-child"), || false);
            let build = || {
                Body {
                    inputs: crate::ComponentInputs::new(),
                    state: state.clone(),
                }
                .child(View::text("extra"))
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build(), cx);
            let root = reconciler.root().unwrap();
            assert_eq!(reconciler.node(root).unwrap().children.len(), 2);

            state.set(true);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::Rebuilt,
                "the retained input survives without rebuilding its provider"
            );
            assert_eq!(
                body(
                    reconciler
                        .node(reconciler.node(root).unwrap().children[0])
                        .unwrap()
                ),
                "on"
            );
            let root = reconciler.root().unwrap();
            assert_eq!(reconciler.node(root).unwrap().children.len(), 2);
        });
    }

    #[test]
    fn named_and_default_inputs_project_values_without_rebuilding_the_provider() {
        use crate::Slotted;
        use crate::reactive::signal::{Signal, SignalStore};
        use crate::tree::element::span;
        use crate::view::{Component, View};

        #[derive(PartialEq, crate::Component)]
        struct Receiver {
            #[ui(root)]
            root: crate::RootAttributes,
            #[ui(key)]
            identity: crate::Identity,
            #[ui(children, slots)]
            inputs: crate::ComponentInputs,
            expanded: Signal<bool>,
        }

        impl Receiver {
            fn expanded(mut self, expanded: Signal<bool>) -> Self {
                self.expanded = expanded;
                self
            }
        }
        impl Component for Receiver {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let expanded = self.expanded.get();
                let header = cx.slot("header").unwrap();
                let children = cx.children();
                div()
                    .child(text(if expanded { "open" } else { "closed" }))
                    .child(text("").child(header))
                    .child(div().child(children))
            }
        }

        #[derive(PartialEq)]
        struct Provider {
            expanded: Signal<bool>,
            runs: Rc<std::cell::Cell<usize>>,
            label: &'static str,
            clicks: Rc<RefCell<Vec<&'static str>>>,
        }

        impl crate::view::ComponentDefinition for Provider {}
        impl Component for Provider {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                self.runs.set(self.runs.get() + 1);
                let label = self.label;
                let clicks = Rc::clone(&self.clicks);
                Receiver {
                    root: crate::RootAttributes::new(),
                    identity: crate::Identity::new(),
                    inputs: crate::ComponentInputs::new(),
                    expanded: self.expanded.clone(),
                }
                .class("receiver")
                .key("receiver")
                .expanded(self.expanded.clone())
                .slot("header", span("first "))
                .slot("header", span("second"))
                .slot("unused", crate::view::Children::default())
                .child(text(label).on_click(move || clicks.borrow_mut().push(label)))
            }
        }

        with_cx(|cx| {
            let store = SignalStore::shared();
            cx.attach_signals(Rc::clone(&store));
            let expanded = Signal::new(&store, Id::str("slot-expanded"), || false);
            let runs = Rc::new(std::cell::Cell::new(0));
            let clicks = Rc::new(RefCell::new(Vec::new()));
            let mut reconciler = Reconciler::new();
            reconciler.render(
                Provider {
                    expanded: expanded.clone(),
                    runs: Rc::clone(&runs),
                    label: "body",
                    clicks: Rc::clone(&clicks),
                },
                cx,
            );
            let root = reconciler.root().unwrap();
            let children = reconciler.node(root).unwrap().children.clone();
            assert_eq!(reconciler.node_count(), 5);
            assert!(
                reconciler
                    .node(root)
                    .unwrap()
                    .style
                    .as_ref()
                    .unwrap()
                    .classes
                    .contains(&crate::view::Class::str("receiver"))
            );
            assert_eq!(body(reconciler.node(children[1]).unwrap()), "first second");
            let inspector = reconciler.inspect();
            let header_projection = inspector
                .projections()
                .find(|projection| {
                    projection.channel() == Some(crate::tree::slot::SlotName::new("header"))
                })
                .unwrap();
            assert_eq!(header_projection.outputs().count(), 0);
            assert_eq!(header_projection.spans(), 0..2);
            let source_scope = header_projection.origin().unwrap();
            let receiver_scope = header_projection.receiver();
            assert_ne!(source_scope, receiver_scope);
            let receiver = inspector.scope(receiver_scope).unwrap();
            let channels = receiver
                .inputs()
                .map(|input| (input.name().map(|name| name.as_str()), input.declarations()))
                .collect::<Vec<_>>();
            assert_eq!(
                channels,
                [(None, 1), (Some("header"), 2), (Some("unused"), 1)]
            );
            assert_eq!(inspector.scope(source_scope).unwrap().inputs().count(), 0);
            assert!(
                !inspector
                    .projections()
                    .any(|projection| projection.channel()
                        == Some(crate::tree::slot::SlotName::new("unused")))
            );
            assert!(
                inspector
                    .scopes()
                    .filter(|scope| scope.kind() == crate::tree::inspect::ScopeKind::Element)
                    .all(|scope| scope.inputs().count() == 0)
            );
            assert_eq!(header_projection.parent(), children[1]);
            assert!(
                inspector
                    .scope(header_projection.insertion_scope())
                    .is_some()
            );
            assert_eq!(inspector.element(children[1]).unwrap().parent(), Some(root));
            assert_eq!(
                inspector
                    .element(root)
                    .unwrap()
                    .children()
                    .collect::<Vec<_>>(),
                children.as_slice()
            );
            expanded.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(runs.get(), 1);
            assert_eq!(
                reconciler
                    .inspect()
                    .scope(receiver_scope)
                    .unwrap()
                    .inputs()
                    .count(),
                3
            );
            assert_eq!(reconciler.node(root).unwrap().children, children);
            assert!(
                reconciler
                    .node(root)
                    .unwrap()
                    .style
                    .as_ref()
                    .unwrap()
                    .classes
                    .contains(&crate::view::Class::str("receiver"))
            );
            assert_eq!(body(reconciler.node(children[0]).unwrap()), "open");
            assert_eq!(body(reconciler.node(children[1]).unwrap()), "first second");
            let body_node = reconciler.node(children[2]).unwrap().children[0];
            assert_eq!(body(reconciler.node(body_node).unwrap()), "body");
            assert_eq!(reconciler.projections.len(), 2);
            reconciler.render(
                Provider {
                    expanded,
                    runs: Rc::clone(&runs),
                    label: "updated",
                    clicks: Rc::clone(&clicks),
                },
                cx,
            );
            assert_eq!(runs.get(), 2);
            assert_eq!(body(reconciler.node(body_node).unwrap()), "updated");
            let event = crate::input::event::Event::PointerReleased {
                pos: crate::foundation::geom::Point::ZERO,
                button: crate::input::event::PointerButton::Primary,
            };
            let mut event_cx = crate::input::handlers::EventCtx::new(&event, body_node, None);
            reconciler
                .node(body_node)
                .unwrap()
                .handlers
                .dispatch(crate::input::handlers::EventKind::Click, &mut event_cx);
            assert_eq!(*clicks.borrow(), ["updated"]);
            let root_clicks = Rc::clone(&clicks);
            let kept = Receiver {
                root: crate::RootAttributes::new(),
                identity: crate::Identity::new(),
                inputs: crate::ComponentInputs::new(),
                expanded: crate::Signal::new(&store, Id::str("kept"), || false),
            }
            .slot("header", span("kept"))
            .on_click(move || root_clicks.borrow_mut().push("receiver"));
            let kept = View::from(kept);
            reconciler.render(kept.clone(), cx);
            reconciler.render(kept, cx);
            assert_eq!(reconciler.projections.len(), 2);
            let root = reconciler.root().unwrap();
            let mut event_cx = crate::input::handlers::EventCtx::new(&event, root, None);
            reconciler
                .node(root)
                .unwrap()
                .handlers
                .dispatch(crate::input::handlers::EventKind::Click, &mut event_cx);
            assert_eq!(*clicks.borrow(), ["updated", "receiver"]);
            reconciler.render(div(), cx);
            assert!(reconciler.projections.is_empty());
        });
    }

    #[test]
    fn repeated_projection_uses_insertion_env_and_independent_keyed_scopes() {
        use crate::reactive::signal::{Signal, SignalStore};
        use crate::view::{Component, Provider, View};

        struct Leaf {
            branch: Signal<bool>,
            runs: Rc<RefCell<Vec<(Id, u32)>>>,
            lifecycle: Rc<RefCell<Vec<(Id, bool)>>>,
            leases: Rc<RefCell<Vec<crate::TaskScope>>>,
        }
        impl PartialEq for Leaf {
            fn eq(&self, other: &Self) -> bool {
                self.branch == other.branch
                    && Rc::ptr_eq(&self.runs, &other.runs)
                    && Rc::ptr_eq(&self.lifecycle, &other.lifecycle)
                    && Rc::ptr_eq(&self.leases, &other.leases)
            }
        }
        impl crate::view::ComponentDefinition for Leaf {}
        impl Component for Leaf {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let value = cx
                    .env
                    .as_ref()
                    .and_then(|env| env.property::<u32>())
                    .copied()
                    .unwrap();
                self.runs.borrow_mut().push((cx.scope(), value));
                text(value.to_string()).key(Id::of(self.branch.get()))
            }

            fn on_mount(&self, cx: &mut Cx<'_>) {
                self.lifecycle.borrow_mut().push((cx.scope(), true));
                self.leases.borrow_mut().push(cx.tasks());
            }

            fn on_unmount(&self, cx: &mut Cx<'_>) {
                self.lifecycle.borrow_mut().push((cx.scope(), false));
            }
        }
        #[derive(PartialEq, crate::Component)]
        struct Receiver {
            #[ui(children)]
            inputs: crate::ComponentInputs,
            preceding: usize,
        }
        impl Component for Receiver {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let content = cx.children();
                let mut preceding = crate::Children::default();
                for _ in 0..self.preceding {
                    preceding.push(div());
                }
                let env = |value| {
                    let mut props = crate::Props::new();
                    props.set(value);
                    crate::Env::with_props(None, (), props)
                };
                div()
                    .child(View::provide(
                        Provider::new(env(11u32)),
                        div()
                            .child(preceding)
                            .child(content.clone())
                            .child(content.clone())
                            .child(text("tail")),
                    ))
                    .child(View::provide(
                        Provider::new(env(29u32)),
                        div().child(content),
                    ))
            }
        }
        with_cx(|cx| {
            let store = SignalStore::shared();
            cx.attach_signals(Rc::clone(&store));
            let branch = Signal::new(&store, Id::str("projected-branch"), || false);
            let runs = Rc::new(RefCell::new(Vec::new()));
            let lifecycle = Rc::new(RefCell::new(Vec::new()));
            let leases = Rc::new(RefCell::new(Vec::new()));
            let driver = crate::tasks::TaskDriver::new(|| {});
            let mut reconciler = Reconciler::new();
            reconciler.attach_tasks(driver.scope());
            reconciler.render(
                Receiver {
                    inputs: crate::ComponentInputs::new(),
                    preceding: 0,
                }
                .child(
                    View::from(Leaf {
                        branch: branch.clone(),
                        runs: Rc::clone(&runs),
                        lifecycle: Rc::clone(&lifecycle),
                        leases: Rc::clone(&leases),
                    })
                    .key("leaf"),
                ),
                cx,
            );
            assert_eq!(runs.borrow().len(), 3);
            assert_ne!(runs.borrow()[0].0, runs.borrow()[1].0);
            assert_eq!(runs.borrow()[0].1, 11);
            assert_eq!(runs.borrow()[1].1, 11);
            assert_eq!(runs.borrow()[2].1, 29);
            let outputs = reconciler
                .inspect()
                .projections()
                .flat_map(|projection| projection.outputs().collect::<Vec<_>>())
                .collect::<Vec<_>>();
            assert_eq!(outputs.len(), 3);
            let receiver = reconciler.root().unwrap();
            let first = reconciler.node(receiver).unwrap().children[0];
            let tail = *reconciler.node(first).unwrap().children.last().unwrap();
            for preceding in [2, 1, 0] {
                reconciler.render(
                    Receiver {
                        inputs: crate::ComponentInputs::new(),
                        preceding,
                    }
                    .child(
                        View::from(Leaf {
                            branch: branch.clone(),
                            runs: Rc::clone(&runs),
                            lifecycle: Rc::clone(&lifecycle),
                            leases: Rc::clone(&leases),
                        })
                        .key("leaf"),
                    ),
                    cx,
                );
                let current = reconciler
                    .inspect()
                    .projections()
                    .flat_map(|projection| projection.outputs().collect::<Vec<_>>())
                    .collect::<Vec<_>>();
                assert_eq!(
                    current, outputs,
                    "sequence length cannot remount later sites"
                );
                let runs = runs.borrow();
                let (batches, remainder) = runs.as_chunks::<3>();
                assert!(remainder.is_empty());
                assert!(batches.iter().all(|batch| batch == &batches[0]));
                assert_eq!(lifecycle.borrow().len(), 3);
                for lease in leases.borrow().iter() {
                    lease.spawn(async {}).unwrap();
                }
                assert_eq!(body(reconciler.node(tail).unwrap()), "tail");
            }
            let before = runs.borrow().len();
            branch.set(true);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            assert_eq!(runs.borrow().len(), before + 3);
            let updated = reconciler
                .inspect()
                .projections()
                .flat_map(|projection| projection.outputs().collect::<Vec<_>>())
                .collect::<Vec<_>>();
            assert_eq!(updated.len(), 3);
            assert!(updated.iter().all(|output| !outputs.contains(output)));
            assert!(
                updated
                    .iter()
                    .all(|output| reconciler.node(*output).is_some_and(|node| !node.held))
            );
            assert!(reconciler.release_held(outputs[0], cx));
            assert!(
                updated
                    .iter()
                    .all(|output| reconciler.node(*output).is_some())
            );
            reconciler.render(div(), cx);
            reconciler.advance_paint(cx);
            for lease in leases.borrow().iter() {
                assert!(matches!(
                    lease.spawn(async {}),
                    Err(crate::SpawnError::OwnerClosed)
                ));
            }
            let lifecycle = lifecycle.borrow();
            assert_eq!(lifecycle.len(), 6);
            for (scope, mounted) in &lifecycle[..3] {
                assert!(*mounted);
                assert_eq!(
                    lifecycle
                        .iter()
                        .filter(|entry| **entry == (*scope, false))
                        .count(),
                    1
                );
            }
        });
    }

    #[test]
    fn retired_resource_snapshots_survive_replacement_at_the_same_scope_path() {
        use crate::render::draw::{Canvas, CanvasId, DrawList, ImageEntry, ImageSource, Sampling};
        use crate::view::{Component, View};

        #[derive(PartialEq)]
        struct Body(u64);

        impl crate::view::ComponentDefinition for Body {}
        impl Component for Body {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let picture = ImageEntry {
                    id: 7,
                    width: 1,
                    height: 1,
                    source: ImageSource::Pixels(std::sync::Arc::new(vec![self.0 as u8; 4])),
                    colour: crate::foundation::colour::ContentColour::SDR,
                    sampling: Sampling::Smooth,
                };
                let mut list = DrawList::default();
                list.push_image(picture.clone());
                list.push_image(ImageEntry {
                    id: 8,
                    source: ImageSource::Canvas(CanvasId(9)),
                    ..picture.clone()
                });
                cx.register_image(picture);
                cx.canvas(Canvas {
                    id: CanvasId(8),
                    size: (1, 1),
                    version: self.0,
                    list,
                });
                cx.canvas(Canvas {
                    id: CanvasId(9),
                    size: (1, 1),
                    version: self.0,
                    list: DrawList::default(),
                });
                div()
            }
        }

        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            reconciler.render(Body(1), cx);
            let first = reconciler.root().unwrap();
            let scope = reconciler.component_scopes(first)[0];
            let first_resources = std::rc::Rc::downgrade(&reconciler.resources);
            reconciler.render(View::empty(), cx);
            assert_eq!(
                (
                    cx.take_image_requests().len(),
                    cx.take_canvas_requests().len()
                ),
                (0, 0)
            );
            reconciler.render(Body(2), cx);
            let second = reconciler.root().unwrap();
            assert_eq!(reconciler.component_scopes(second)[0], scope);
            reconciler.render(View::empty(), cx);
            reconciler.render(Body(3), cx);
            for (node, version) in [(first, 1), (second, 2)] {
                let snapshot = &reconciler.retired_resources[&node];
                let images = &snapshot.images[&scope];
                let canvases = &snapshot.canvases[&scope];
                assert_eq!(images[0].pixels().unwrap().as_slice(), &[version as u8; 4]);
                assert_eq!(
                    canvases
                        .iter()
                        .map(|canvas| canvas.version)
                        .collect::<Vec<_>>(),
                    [version, version]
                );
                assert!(std::sync::Arc::ptr_eq(
                    images[0].pixels().unwrap(),
                    canvases[0].list.images[0].pixels().unwrap()
                ));
                assert!(matches!(
                    canvases[0].list.images[1].source,
                    ImageSource::Canvas(CanvasId(9))
                ));
            }
            assert_eq!(reconciler.resources.canvases[&scope][0].version, 3);
            reconciler.advance_paint(cx);
            assert!(reconciler.retired_resources.is_empty());
            assert!(first_resources.upgrade().is_none());
            assert!(reconciler.node(first).is_none());
            assert!(reconciler.node(second).is_none());
            assert_eq!(
                cx.take_canvas_requests()
                    .iter()
                    .map(|canvas| canvas.version)
                    .collect::<Vec<_>>(),
                [3, 3]
            );
        });
    }

    #[test]
    fn resources_follow_retained_scope_lifetimes() {
        use crate::reactive::signal::SignalStore;
        use crate::view::{Component, View};
        #[derive(PartialEq)]
        struct Body(crate::Signal<bool>, u64);
        impl crate::view::ComponentDefinition for Body {}
        impl Component for Body {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                if self.0.get() {
                    cx.canvas(crate::render::draw::Canvas {
                        id: crate::render::draw::CanvasId(self.1),
                        size: (1, 1),
                        version: 1,
                        list: crate::render::draw::DrawList::default(),
                    });
                }
                View::text("body")
            }

            fn on_unmount(&self, cx: &mut Cx<'_>) {
                cx.canvas(crate::render::draw::Canvas {
                    id: crate::render::draw::CanvasId(self.1 + 100),
                    size: (1, 1),
                    version: 1,
                    list: crate::render::draw::DrawList::default(),
                });
            }
        }
        with_cx(|cx| {
            cx.attach_signals(SignalStore::shared());
            let a = crate::Signal::new(cx.signals().unwrap(), Id::str("a"), || true);
            let b = crate::Signal::new(cx.signals().unwrap(), Id::str("b"), || true);
            let build = || {
                View::from(
                    View::row()
                        .child(View::from(Body(a.clone(), 1)))
                        .child(View::from(Body(b.clone(), 2))),
                )
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build(), cx);
            assert_eq!(cx.take_canvas_requests().len(), 2);
            reconciler.render(build(), cx);
            assert_eq!(cx.take_canvas_requests().len(), 2, "复用子树仍输出资源");
            a.set(false);
            assert_eq!(reconciler.rebuild_pending_scopes(cx), BuildOutcome::Rebuilt);
            let canvases = cx.take_canvas_requests();
            assert_eq!(
                canvases
                    .iter()
                    .map(|canvas| canvas.id.0)
                    .collect::<Vec<_>>(),
                [2]
            );
            reconciler.render(View::empty(), cx);
            reconciler.render(build(), cx);
            reconciler.advance_paint(cx);
            assert_eq!(
                cx.take_canvas_requests()
                    .iter()
                    .map(|canvas| canvas.id.0)
                    .collect::<Vec<_>>(),
                [2],
                "retired instances cannot publish into a replacement's scope"
            );
            reconciler.render(View::empty(), cx);
            reconciler.advance_paint(cx);
            assert!(cx.take_canvas_requests().is_empty(), "卸载后不保留资源");
        });
    }

    /// A queued reader that cannot re-declare itself asks the frame for the full
    /// build; restyling around it would leave its declaration on the old answer.
    #[test]
    fn a_routing_reader_that_cannot_rebuild_asks_for_the_full_render() {
        let log = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let host = || RoutedReads {
                log: Rc::clone(&log),
            };
            reconciler.render(host(), cx);
            assert_eq!(*log.borrow(), ["idle"]);

            let root = reconciler.root().expect("root");
            let scopes = reconciler.component_scopes(root);
            cx.route(crate::cx::Routing {
                hovered_scopes: scopes.clone(),
                ..crate::cx::Routing::default()
            });
            reconciler.invalidate_changed_dependencies(cx);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild,
                "the partial pass has no instance to reply with"
            );

            reconciler.render(host(), cx);
            assert_eq!(
                *log.borrow(),
                ["idle", "hovered"],
                "the full build re-declares the reader"
            );
        });
    }

    /// The app's root reads cannot be replayed by the component it returned.
    #[test]
    fn a_root_function_read_requires_the_full_build() {
        use crate::view::{Component, View};

        #[derive(PartialEq)]
        struct Body;

        impl crate::view::ComponentDefinition for Body {}
        impl Component for Body {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                View::text("body")
            }
        }

        let store = crate::reactive::signal::SignalStore::shared();
        let value = crate::Signal::new(&store, Id::str("root-value"), || 0);
        let mut reconciler = Reconciler::new();
        with_cx(|cx| {
            cx.attach_signals(Rc::clone(&store));
            reconciler.prepare_build(cx);
            let _ = value.get();
            let _ = cx.hovered();
            reconciler.render(Body, cx);
        });

        value.set(1);
        with_cx(|cx| {
            cx.attach_signals(Rc::clone(&store));
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
            let _ = value.get();
            let _ = cx.hovered();
            reconciler.render(Body, cx);
        });

        with_cx(|cx| {
            cx.attach_signals(store);
            cx.route(crate::cx::Routing {
                hovered: Some(Id::str("hover")),
                ..Default::default()
            });
            reconciler.invalidate_changed_dependencies(cx);
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NeedsFullBuild
            );
        });
    }

    /// Reads its component's routed state and records which branch it declared.
    struct RoutedReads {
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    test_declaration!(RoutedReads, |_| None, RoutedReads::props_fingerprint);
    impl RoutedReads {
        fn props_fingerprint(&self) -> Option<u64> {
            Some(0)
        }

        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let hovered = cx.hovered_in_component();
            let focused = cx.focused_in_component();
            let dragging = cx.dragging_in_component();
            let over = cx.drag_target_in_component();
            let state = if focused {
                "focused"
            } else if dragging {
                "dragging"
            } else if over {
                "over"
            } else if hovered {
                "hovered"
            } else {
                "idle"
            };
            self.log.borrow_mut().push(state);
            text(state).declare(cx, tree)
        }
    }

    /// Routed state reaches a template through its declaration path, and a change in it
    /// rebuilds exactly the component that read it.
    #[test]
    fn a_component_redeclares_when_routed_state_reaches_its_scope() {
        let log = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            let mut reconciler = Reconciler::new();
            let host = || RoutedReads {
                log: Rc::clone(&log),
            };

            let first = reconciler.render_with_stats(host(), cx);
            assert_eq!(first.mounted, 1);
            assert_eq!(*log.borrow(), ["idle"]);
            let root = reconciler.root().expect("root");
            let scopes = reconciler.component_scopes(root);
            assert_eq!(scopes.len(), 1, "the component is its own only scope");

            cx.route(crate::cx::Routing {
                hovered_scopes: scopes.clone(),
                ..crate::cx::Routing::default()
            });
            let stats = reconciler.render_with_stats(host(), cx);
            assert_eq!(stats.skipped, 0, "the component read a changed hover");
            assert_eq!(*log.borrow(), ["idle", "hovered"]);

            cx.route(crate::cx::Routing {
                focused_scopes: scopes.clone(),
                ..crate::cx::Routing::default()
            });
            let stats = reconciler.render_with_stats(host(), cx);
            assert_eq!(stats.skipped, 0, "the component read a changed focus");
            assert_eq!(*log.borrow(), ["idle", "hovered", "focused"]);

            cx.route(crate::cx::Routing {
                dragging_scopes: scopes.clone(),
                ..crate::cx::Routing::default()
            });
            let stats = reconciler.render_with_stats(host(), cx);
            assert_eq!(stats.skipped, 0, "the component read a changed drag");
            assert_eq!(*log.borrow(), ["idle", "hovered", "focused", "dragging"]);

            cx.route(crate::cx::Routing {
                drag_target_scopes: scopes,
                ..crate::cx::Routing::default()
            });
            let stats = reconciler.render_with_stats(host(), cx);
            assert_eq!(stats.skipped, 0, "the component read a changed target");
            assert_eq!(
                *log.borrow(),
                ["idle", "hovered", "focused", "dragging", "over"]
            );

            let stats = reconciler.render_with_stats(host(), cx);
            assert_eq!(stats.skipped, 1, "the same routed state still holds");
            assert_eq!(
                *log.borrow(),
                ["idle", "hovered", "focused", "dragging", "over"]
            );
        });
    }

    #[test]
    fn a_child_resolves_from_the_parent_record_of_the_same_pass() {
        use crate::style::StyleResolver;
        use crate::view::View;

        // The value names the path depth, so the parent seen by a child is checkable.
        struct Depths(Rc<RefCell<Vec<Option<u64>>>>);
        impl StyleResolver for Depths {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                _sink: &mut crate::style::StyleSink,
            ) -> Rc<dyn std::any::Any> {
                let seen = input
                    .parent
                    .and_then(|value| value.downcast_ref::<u64>())
                    .copied();
                self.0.borrow_mut().push(seen);
                Rc::new(input.element.ancestors().count() as u64 + 1)
            }
        }

        let seen = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            cx.attach_style_resolver(Some(Rc::new(Depths(Rc::clone(&seen)))), None);
            let mut reconciler = Reconciler::new();
            reconciler.render(
                View::from(View::row().child(View::row().child(View::text("leaf")))),
                cx,
            );
        });
        assert_eq!(
            *seen.borrow(),
            [None, Some(1), Some(2)],
            "each node's parent snapshot is the one the same pass resolved for its parent"
        );
    }

    #[test]
    fn a_sheet_colour_reaches_a_text_leaf_and_leaves_with_the_rule() {
        use crate::foundation::geom::Color;
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{Class, View};

        let red = Color::rgb(1.0, 0.0, 0.0);

        // The stated class is the observed input: adding it names the colour, removing
        // it takes the rule away. Every other node inherits the snapshot.
        struct Ink {
            red: Color,
        }
        impl StyleResolver for Ink {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                let inherited = input
                    .parent
                    .and_then(|value| value.downcast_ref::<Option<Color>>())
                    .copied()
                    .flatten();
                let lit = input.element.has_class(Class::str("tinted"));
                let color = if lit { Some(self.red) } else { inherited };
                if let Some(color) = color {
                    sink.ink(color);
                }
                Rc::new(color)
            }
        }

        with_cx(|cx| {
            cx.attach_style_resolver(Some(Rc::new(Ink { red })), None);
            let mut reconciler = Reconciler::new();
            let plain = || View::from(View::row().child(View::text("leaf")));
            let tinted = || View::from(View::row().class("tinted").child(View::text("leaf")));
            let leaf_ink = |reconciler: &Reconciler| {
                let root = reconciler.root().expect("root");
                let leaf = reconciler.node(root).expect("root").children[0];
                paragraph(reconciler.node(leaf).expect("leaf")).ink()
            };

            reconciler.render(plain(), cx);
            let declared = leaf_ink(&reconciler);

            reconciler.render(tinted(), cx);
            assert_eq!(
                leaf_ink(&reconciler),
                red,
                "an inherited colour reaches a leaf that states no facts"
            );

            reconciler.render(tinted(), cx);
            assert_eq!(
                leaf_ink(&reconciler),
                red,
                "a pass with no changed input keeps the inherited colour"
            );

            reconciler.render(plain(), cx);
            assert_eq!(
                leaf_ink(&reconciler),
                declared,
                "a rule that stopped applying restores the declared ink"
            );
        });
    }

    #[test]
    fn an_unchanged_pass_resolves_nothing_and_an_inline_change_only_folds() {
        use crate::foundation::geom::Color;
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::View;
        use std::cell::Cell;

        struct Count(Rc<Cell<usize>>, Rc<()>);
        impl StyleResolver for Count {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                self.0.set(self.0.get() + 1);
                if let Some(color) = input.inputs.read::<Color>(input.input_reads) {
                    sink.fill(color);
                }
                self.1.clone()
            }
        }

        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        with_cx(|cx| {
            let calls = Rc::new(Cell::new(0));
            cx.attach_style_resolver(Some(Rc::new(Count(Rc::clone(&calls), Rc::new(())))), None);
            let mut reconciler = Reconciler::new();
            let build = |color| View::from(View::row().background(color).child(View::text("leaf")));
            let background = |reconciler: &Reconciler| {
                let root = reconciler.root().expect("root");
                reconciler
                    .node(root)
                    .expect("root")
                    .element
                    .declared_paint()
                    .fill
            };

            reconciler.render(build(red), cx);
            assert_eq!(calls.get(), 2, "the first pass resolves every element");

            calls.set(0);
            reconciler.render(build(red), cx);
            assert_eq!(calls.get(), 0, "an unchanged pass resolves nothing");
            assert_eq!(background(&reconciler), red);

            reconciler.render(build(blue), cx);
            assert_eq!(
                calls.get(),
                0,
                "an inline declaration change folds without a selector match"
            );
            assert_eq!(background(&reconciler), blue);
            for color in [red, blue] {
                calls.set(0);
                reconciler.render(
                    View::from(View::row().style_input(color).child(View::text("leaf"))),
                    cx,
                );
                assert_eq!(
                    calls.get(),
                    1,
                    "a node input recascades only its owning node when the snapshot stays equal"
                );
                assert_eq!(background(&reconciler), color);
            }
            let signals = crate::reactive::signal::SignalStore::shared();
            cx.attach_signals(signals.clone());
            let color = crate::Signal::new(&signals, Id::str("local-fill"), || red);
            reconciler.render(
                View::from(
                    View::row()
                        .style_signal(color.clone())
                        .child(View::text("leaf")),
                ),
                cx,
            );
            calls.set(0);
            color.set(blue);
            reconciler.restyle(cx);
            assert_eq!(
                calls.get(),
                1,
                "a live input does not mark descendants as provider readers"
            );
            assert_eq!(background(&reconciler), blue);
        });
    }

    #[test]
    fn a_text_leaf_reads_the_fill_a_stylesheet_class_states() {
        use crate::Color;
        use crate::style::{StyleNeeds, StyleResolver, StyleSink};
        use crate::view::View;
        use std::cell::Cell;

        // A stylesheet resolver reports whether it was asked for the box paint on
        // the one element in this tree: a text leaf with content but no inline box.
        struct Leaf(Rc<Cell<bool>>);
        impl StyleResolver for Leaf {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                self.0.set(input.needs.contains(StyleNeeds::FILL));
                if input.needs.contains(StyleNeeds::FILL) {
                    sink.fill(Color::rgb(1.0, 0.0, 0.0));
                }
                Rc::new(())
            }
        }

        with_cx(|cx| {
            let asks_for_fill = Rc::new(Cell::new(false));
            cx.attach_style_resolver(Some(Rc::new(Leaf(Rc::clone(&asks_for_fill)))), None);
            let mut reconciler = Reconciler::new();
            reconciler.render(View::from(View::text("leaf")), cx);
            assert!(
                asks_for_fill.get(),
                "a content leaf must be asked for its background even without an inline box"
            );
            let root = reconciler.root().expect("root");
            assert_eq!(
                reconciler
                    .node(root)
                    .expect("root")
                    .element
                    .declared_paint()
                    .fill,
                Color::rgb(1.0, 0.0, 0.0),
                "the class fill must reach the text leaf's box"
            );
        });
    }

    #[test]
    fn a_hover_move_between_siblings_leaves_the_other_subtree_alone() {
        use crate::cx::Routing;
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::View;
        use std::cell::Cell;

        struct Count(Rc<Cell<usize>>);
        impl StyleResolver for Count {
            fn style(
                &self,
                _input: crate::style::StyleInput<'_>,
                _sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                self.0.set(self.0.get() + 1);
                Rc::new(())
            }
        }

        with_cx(|cx| {
            let calls = Rc::new(Cell::new(0));
            cx.attach_style_resolver(Some(Rc::new(Count(Rc::clone(&calls)))), None);
            let mut reconciler = Reconciler::new();
            let build = || {
                let branch = |name| View::row().child(View::text(name));
                View::from(
                    View::row()
                        .child(branch("a"))
                        .child(branch("b"))
                        .child(branch("c")),
                )
            };
            reconciler.render(build(), cx);

            let root = reconciler.root().expect("root");
            let root_node = reconciler.node(root).expect("root");
            let route = root_node.route;
            let branches: Vec<Id> = root_node
                .children
                .iter()
                .map(|child| reconciler.node(*child).expect("branch").route)
                .collect();
            let hover = |cx: &mut Cx<'_>, index: usize| {
                cx.route(Routing {
                    hovered: Some(branches[index]),
                    hovered_path: vec![route, branches[index]],
                    ..Routing::default()
                });
            };

            // The first hop changes the root's own hovered state too; only a move
            // between siblings shares an unchanged ancestor.
            hover(cx, 2);
            reconciler.render(build(), cx);

            calls.set(0);
            hover(cx, 0);
            reconciler.render(build(), cx);
            assert_eq!(
                calls.get(),
                4,
                "the two hovered subtrees restyle and the third is reused"
            );
        });
    }

    #[test]
    fn the_engine_supplies_sibling_bits_and_the_control_supplies_its_own() {
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{StateSet, View};

        struct States(Rc<RefCell<Vec<StateSet>>>);
        impl StyleResolver for States {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                _sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                self.0.borrow_mut().push(input.element.state());
                Rc::new(())
            }
        }

        let states = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            cx.attach_style_resolver(Some(Rc::new(States(Rc::clone(&states)))), None);
            let mut reconciler = Reconciler::new();
            reconciler.render(
                View::from(
                    View::row()
                        .child(View::text("a"))
                        .child(View::text("b").checked(true).selected(true).selected(false)),
                ),
                cx,
            );
        });

        assert_eq!(
            *states.borrow(),
            [
                StateSet::READ_ONLY,
                StateSet::FIRST_CHILD.union(StateSet::READ_ONLY),
                StateSet::LAST_CHILD
                    .union(StateSet::CHECKED)
                    .union(StateSet::READ_ONLY),
            ],
            "the root has no parent, and a control's own bits join the engine's"
        );
    }

    #[test]
    fn a_control_state_change_rematches_instead_of_only_folding_the_declaration() {
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{Class, ControlState, Role};
        use std::cell::Cell;

        struct Count {
            calls: Rc<Cell<usize>>,
            changes_layout: Rc<Cell<bool>>,
        }
        impl StyleResolver for Count {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                self.calls.set(self.calls.get() + 1);
                if self.changes_layout.get() && input.element.role() == Some(Role::SWITCH) {
                    sink.padding(crate::Insets::all(12.0));
                }
                Rc::new(())
            }
        }

        struct Control(bool);
        test_declaration!(Control);
        impl Control {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                let root = div().declare(cx, tree);
                let child = div().declare(cx, tree);
                tree.children(root, [child]);
                tree.set_role(root, Some(Role::SWITCH));
                tree.set_class(root, Class::str("control"), true);
                tree.set_class(root, Class::str("control"), true);
                tree.set_class(root, Class::str("temporary"), true);
                tree.set_class(root, Class::str("temporary"), false);
                tree.set_state(root, ControlState::SELECTED, true);
                tree.set_state(root, ControlState::CHECKED, !self.0);
                tree.set_state(root, ControlState::CHECKED, self.0);
                tree.set_role(child, Some(Role::SLIDER));
                tree.set_role(child, None);
                tree.set_class(child, Class::str("temporary"), true);
                tree.set_class(child, Class::str("temporary"), false);
                tree.set_state(child, ControlState::CHECKED, true);
                tree.set_state(child, ControlState::CHECKED, false);
                assert!(tree.style(child).is_none());
                root
            }
        }

        with_cx(|cx| {
            let calls = Rc::new(Cell::new(0));
            let changes_layout = Rc::new(Cell::new(false));
            cx.attach_style_resolver(
                Some(Rc::new(Count {
                    calls: Rc::clone(&calls),
                    changes_layout: Rc::clone(&changes_layout),
                })),
                None,
            );
            let mut reconciler = Reconciler::new();
            reconciler.render(Control(false), cx);
            for node in reconciler.arena.iter_mut() {
                node.element.state.layout.dirty = false;
            }

            calls.set(0);
            reconciler.render(Control(false), cx);
            assert_eq!(calls.get(), 0, "an unchanged state reuses the record");

            reconciler.render(Control(true), cx);
            assert_eq!(
                calls.get(),
                2,
                "a changed ancestor state rematches its subtree"
            );
            let root = reconciler
                .node(reconciler.root().expect("root"))
                .expect("node");
            let facts = root.style.as_ref().expect("facts");
            assert_eq!(facts.role, Some(Role::SWITCH));
            assert_eq!(facts.classes, [Class::str("control")]);
            assert_eq!(
                facts.states,
                ControlState::CHECKED.union(ControlState::SELECTED)
            );
            assert!(
                root.decl.is_none(),
                "fact edits do not create inline declarations"
            );
            assert!(
                reconciler
                    .arena
                    .iter()
                    .all(|node| !node.element.state.layout.dirty),
                "changed selector facts alone do not invalidate layout"
            );

            calls.set(0);
            reconciler.render(Control(true), cx);
            assert_eq!(
                calls.get(),
                0,
                "repeated edits with the same final facts reuse styles"
            );

            changes_layout.set(true);
            reconciler.render(Control(false), cx);
            assert!(
                reconciler
                    .node(reconciler.root().expect("root"))
                    .expect("node")
                    .element
                    .state
                    .layout
                    .dirty,
                "a changed resolved layout still invalidates measurement"
            );
        });
    }

    #[test]
    fn live_control_states_restyle_without_rebuilding_and_release_their_bindings() {
        use crate::reactive::signal::SignalStore;
        use crate::style::{StyleInput, StyleResolver, StyleSink};
        use crate::view::{ControlState, StateSet, View};
        use std::cell::Cell;

        struct States(Rc<RefCell<Vec<StateSet>>>);
        impl StyleResolver for States {
            fn style(&self, input: StyleInput<'_>, _sink: &mut StyleSink) -> Rc<dyn std::any::Any> {
                self.0.borrow_mut().push(input.element.state());
                Rc::new(())
            }
        }

        struct Bound {
            signal: crate::Signal<bool>,
            superseded: crate::Signal<bool>,
            builds: Rc<Cell<usize>>,
        }
        test_declaration!(Bound);
        impl Bound {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                self.builds.set(self.builds.get() + 1);
                div()
                    .state(ControlState::CHECKED, true)
                    .state_signal(
                        ControlState::CHECKED.union(ControlState::SELECTED),
                        self.superseded,
                    )
                    .state(ControlState::SELECTED, true)
                    .checked_signal(self.signal)
                    .child(div())
                    .declare(cx, tree)
            }
        }

        with_cx(|cx| {
            let signals = SignalStore::shared();
            cx.attach_signals(signals.clone());
            let signal = crate::Signal::new(&signals, Id::str("checked"), || false);
            let superseded = crate::Signal::new(&signals, Id::str("superseded"), || false);
            let states = Rc::new(RefCell::new(Vec::new()));
            let builds = Rc::new(Cell::new(0));
            cx.attach_style_resolver(Some(Rc::new(States(states.clone()))), None);
            let build = |signal: crate::Signal<bool>| {
                div()
                    .child(Bound {
                        signal: signal.clone(),
                        superseded: superseded.clone(),
                        builds: builds.clone(),
                    })
                    .child(View::from(
                        View::row()
                            .checked(true)
                            .state_signal(ControlState::CHECKED, superseded.clone())
                            .checked_signal(signal)
                            .selected(true)
                            .child(View::text("child")),
                    ))
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build(signal.clone()), cx);
            let root = reconciler.root().expect("root");
            let children = reconciler.node(root).expect("node").children.clone();
            assert_eq!(
                states.borrow()[1],
                StateSet::FIRST_CHILD
                    .union(StateSet::SELECTED)
                    .union(StateSet::READ_ONLY)
            );
            assert_eq!(
                states.borrow()[3],
                StateSet::LAST_CHILD
                    .union(StateSet::SELECTED)
                    .union(StateSet::READ_ONLY)
            );
            states.borrow_mut().clear();
            for node in reconciler.arena.iter_mut() {
                node.element.state.layout.dirty = false;
            }

            superseded.set(true);
            assert!(
                !signals.borrow().changed(),
                "overwritten bindings never subscribe"
            );
            signal.set(true);
            assert!(
                reconciler.has_pending_style(),
                "a live state wakes the style pass"
            );
            assert_eq!(
                reconciler.rebuild_pending_scopes(cx),
                BuildOutcome::NoBuildNeeded
            );
            reconciler.restyle(cx);
            assert_eq!(
                states.borrow().len(),
                4,
                "both bound subtrees rematch, not their parent"
            );
            assert!(states.borrow()[0].contains(StateSet::CHECKED.union(StateSet::SELECTED)));
            assert!(states.borrow()[2].contains(StateSet::CHECKED.union(StateSet::SELECTED)));
            assert_eq!(builds.get(), 1);
            assert_eq!(reconciler.node(root).expect("node").children, children);
            assert!(
                reconciler
                    .arena
                    .iter()
                    .all(|node| !node.element.state.layout.dirty)
            );

            states.borrow_mut().clear();
            signal.set(true);
            reconciler.restyle(cx);
            assert!(
                states.borrow().is_empty(),
                "a version bump with equal state does not rematch"
            );
            assert!(!signals.borrow().changed());

            let replacement = crate::Signal::new(&signals, Id::str("replacement"), || true);
            reconciler.render(build(replacement.clone()), cx);
            assert!(
                states.borrow().is_empty(),
                "equal resolved state survives rebinding without rematching"
            );
            assert!(
                reconciler
                    .arena
                    .iter()
                    .all(|node| !node.element.state.layout.dirty)
            );
            signal.set(false);
            assert!(
                !signals.borrow().changed(),
                "replacing a binding unsubscribes the old signal"
            );
            replacement.set(false);
            assert!(
                reconciler.has_pending_style(),
                "sharing a signal keeps both subscriptions live"
            );
            reconciler.restyle(cx);

            reconciler.render(div(), cx);
            replacement.set(true);
            assert!(
                !signals.borrow().changed(),
                "removed nodes leave no live state subscription"
            );
        });
    }

    #[test]
    fn a_live_press_sets_the_active_bit_for_the_pressed_subtree() {
        use crate::cx::Routing;
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{StateSet, View};

        struct States(Rc<RefCell<Vec<StateSet>>>);
        impl StyleResolver for States {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                _sink: &mut StyleSink,
            ) -> Rc<dyn std::any::Any> {
                self.0.borrow_mut().push(input.element.state());
                Rc::new(())
            }
        }

        let states = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            cx.attach_style_resolver(Some(Rc::new(States(Rc::clone(&states)))), None);
            let mut reconciler = Reconciler::new();
            let build = || View::from(View::row().child(View::text("a")).child(View::text("b")));
            reconciler.render(build(), cx);

            let root = reconciler.root().expect("root");
            let root_route = reconciler.node(root).expect("root node").route;
            let branch = reconciler.node(root).expect("root node").children[0];
            let branch_route = reconciler.node(branch).expect("branch").route;

            states.borrow_mut().clear();
            cx.route(Routing {
                pressed: Some(branch_route),
                pressed_path: vec![root_route, branch_route],
                ..Routing::default()
            });
            reconciler.render(build(), cx);
        });

        let states = states.borrow();
        assert!(
            states[0].contains(StateSet::ACTIVE) && states[1].contains(StateSet::ACTIVE),
            "the pressed element and its ancestor carry the active bit: {states:?}"
        );
        assert_eq!(
            states[2],
            StateSet::LAST_CHILD.union(StateSet::READ_ONLY),
            "a sibling is not active"
        );
    }

    #[test]
    fn a_style_pass_lands_before_inline_declarations() {
        use crate::foundation::geom::Color;
        use crate::style::StyleResolver;
        use crate::view::{Role, View};

        let green = Color::rgb(0.0, 1.0, 0.0);
        let red = Color::rgb(1.0, 0.0, 0.0);
        struct ButtonSheet {
            green: Color,
        }
        impl StyleResolver for ButtonSheet {
            fn style(
                &self,
                input: crate::style::StyleInput<'_>,
                sink: &mut crate::style::StyleSink,
            ) -> std::rc::Rc<dyn std::any::Any> {
                if input.element.role() == Some(Role::BUTTON) {
                    sink.padding(crate::Insets::all(4.0));
                    sink.fill(self.green);
                }
                std::rc::Rc::new(())
            }
        }

        let mut store = AnimStore::new();
        let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
        cx.attach_style_resolver(Some(std::rc::Rc::new(ButtonSheet { green })), None);
        let mut reconciler = Reconciler::new();
        reconciler.render(
            View::from(View::row().role(Role::BUTTON).background(red)),
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        let node = reconciler.node(root).expect("node");
        assert_eq!(
            node.element.layout.box_model.padding,
            crate::layout::LenInsets::all(4.0)
        );
        let fill = node
            .element
            .paint
            .shapes
            .iter()
            .find_map(|shape| match shape {
                crate::render::draw::Shape::Box { fill, .. } => Some(*fill),
                _ => None,
            })
            .expect("box fill");
        assert_eq!(fill, red, "inline declarations win over the sheet");
    }

    #[test]
    fn a_signal_is_scoped_by_declaration_path_and_part() {
        let store = crate::reactive::signal::SignalStore::shared();
        with_cx(|cx| {
            cx.attach_signals(store.clone());
            let part = Id::str("count");
            let a = cx.with_scope(Id::str("a"), |cx| cx.use_signal(part, || 1i32));
            let again = cx.with_scope(Id::str("a"), |cx| cx.use_signal(part, || 2i32));
            let other = cx.with_scope(Id::str("b"), |cx| cx.use_signal(part, || 3i32));

            assert_eq!(a.id(), again.id());
            assert_eq!(a.get(), 1, "init runs only on first use");
            assert_ne!(a.id(), other.id());
            assert_eq!(other.get(), 3);

            a.update(|n| *n += 1);
            assert_eq!(again.get(), 2, "both handles reach the same cell");
        });
        assert_eq!(store.borrow().len(), 2);
    }
}
