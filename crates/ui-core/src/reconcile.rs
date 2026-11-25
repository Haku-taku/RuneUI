//! The element reconciler: frame declarations in, retained elements out.
//!
//! One walk handles both modes. A declaration replaces its groups and diffs its content;
//! a reused node updates its retained state and returns its own patch. Identity is
//! `(parent, key, template type)`; a removed subtree stays in the arena as `held`
//! until its exit leg is released.

use std::collections::VecDeque;

use smallvec::SmallVec;

use crate::collections::FastMap;
use crate::content::install;
use crate::cx::{Cx, Reuse};
use crate::geom::Point;
use crate::id::{Id, NodeId};
use crate::paint::{PaintProperty, PaintState};
use crate::template::{
    ElementArena, ElementId, ElementTree, Node, NodeInit, NodeInstance, Template, TemplateId,
    node_path,
};
pub(crate) use crate::view::apply_decl as apply_view_decl;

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
}

/// A keyed child keeps its route across reorder; an unkeyed one is placed by
/// position.
fn child_route(parent: Id, identity: Identity, position: u32) -> Id {
    node_path(parent, identity.key, position, identity.template)
}

fn root_route(identity: Identity) -> Id {
    Id::of(("ui-root", identity))
}

impl Identity {
    fn of_node(node: &Node) -> Self {
        Self {
            template: node.template,
            key: node.key,
        }
    }

    fn of_tree(tree: &ElementTree, id: ElementId) -> Self {
        Self {
            template: tree.template_of(id),
            key: tree.key_of(id),
        }
    }
}

/// The retained tree and the one walk that updates it.
pub struct Reconciler {
    arena: ElementArena,
    root: Option<NodeId>,
    /// The app's root function is not replayable through a retained component.
    root_reads: Vec<crate::memo::Dep>,
    images: FastMap<Id, Vec<crate::draw::ImageEntry>>,
    canvases: FastMap<Id, Vec<crate::draw::Canvas>>,
    held: Vec<NodeId>,
    /// Properties a snap cleared this pass; their stored legs go on the next advance.
    paint_resets: Vec<(Id, PaintProperty)>,
    /// The last advance folded a translate, so one more fold is owed when it lands.
    paint_folded: bool,
    /// Reused between renders so a frame does not reallocate the declaration arena.
    tree: ElementTree,
    /// Scopes whose subtree must be rebuilt on the next pass, by declaration path.
    dirty_scopes: crate::collections::FastSet<Id>,
    /// Component values whose subtree was just inserted, mounted after the walk.
    mounted: Vec<NodeInstance>,
    /// Nodes inserted this pass, whose paint state starts at the resolved declaration.
    style_mounts: Vec<NodeId>,
    /// The viewport and root style layer the last pass resolved under. A difference
    /// rematches every element; per-provider versions replace this fallback later.
    style_frame: Option<(crate::geom::Size, Option<std::sync::Arc<crate::env::Env>>)>,
}

/// What [`Reconciler::try_render_dirty`] made of the queue.
///
/// The frame answers them differently: a rebuilt queue finishes the frame, an idle
/// one may still owe a style pass, and a full one cannot be served by either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirtyOutcome {
    /// The queued scopes re-declared in place; the frame is complete.
    Rebuilt,
    /// Nothing was queued, so only another trigger can owe a frame.
    Idle,
    /// A queued scope cannot re-declare itself; only the full build reaches it.
    NeedsFull,
}

impl Reconciler {
    pub fn new() -> Self {
        Self {
            arena: ElementArena::new(),
            root: None,
            root_reads: Vec::new(),
            images: FastMap::default(),
            canvases: FastMap::default(),
            held: Vec::new(),
            paint_resets: Vec::new(),
            paint_folded: false,
            tree: ElementTree::new(),
            dirty_scopes: crate::collections::FastSet::default(),
            mounted: Vec::new(),
            style_mounts: Vec::new(),
            style_frame: None,
        }
    }

    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.arena.get(id)
    }

    /// Mutable node access for the layout and paint passes.
    pub(crate) fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.arena.get_mut(id)
    }

    /// Live nodes, held ones included, in slot order.
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.arena.iter()
    }

    /// Live nodes this frame, held ones included.
    pub fn node_count(&self) -> usize {
        self.arena.len()
    }

    /// The declaration paths of the components that built `id` or contain it, innermost first.
    ///
    /// A template never learns its own routing id, so routed state reaches it through these
    /// paths, which are the ids `Cx::scope` reports inside its `declare`.
    pub fn component_scopes(&self, id: NodeId) -> Vec<Id> {
        let mut scopes = Vec::new();
        let mut current = Some(id);
        while let Some(nid) = current {
            let Some(node) = self.node(nid) else {
                break;
            };
            if let Some(path) = node.path {
                scopes.push(path);
            }
            current = node.parent;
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
    fn mark_dirty_up(&mut self, id: NodeId) {
        let mut next = Some(id);
        while let Some(current) = next {
            let Some(node) = self.arena.get_mut(current) else {
                break;
            };
            node.element.state.layout.dirty = true;
            next = node.parent;
        }
    }

    /// Removed subtrees kept for an exit leg, in retirement order.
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
            if let Some(hooks) = node.instance.as_ref().and_then(|instance| instance.hooks()) {
                hooks.on_unmount(cx);
            }
        }
        self.arena.remove_subtree(id) > 0
    }

    /// Queue the paint legs of a subtree that will never advance again.
    ///
    /// A route can come back on a different node; a stale leg would then be the
    /// value the new node's first transition travels from.
    fn forget_paint_in(&mut self, id: NodeId) {
        let mut routes: SmallVec<[Id; 8]> = SmallVec::new();
        let mut stack: SmallVec<[NodeId; 8]> = SmallVec::new();
        stack.push(id);
        while let Some(current) = stack.pop() {
            let Some(node) = self.arena.get(current) else {
                continue;
            };
            if node.element.state.paint.active() {
                routes.push(node.route);
            }
            stack.extend(node.children.iter().copied());
        }
        for route in routes {
            for property in PaintProperty::ALL {
                self.paint_resets.push((route, property));
            }
        }
    }

    /// Advance every paint property still travelling and fold the translate they owe.
    ///
    /// Returns whether a later frame can still change the picture, which is what keeps
    /// the frame loop awake; a settled tree costs one check per node and no work.
    pub fn advance_paint(&mut self, cx: &mut Cx<'_>) -> bool {
        let now = cx.clock();
        let store = cx.anim_mut();
        for (route, property) in std::mem::take(&mut self.paint_resets) {
            property.forget(store, route);
        }
        let mut travelling = false;
        let mut translate = false;
        for node in self.arena.iter_mut() {
            if !node.element.state.paint.active() {
                continue;
            }
            let route = node.route;
            node.element.state.paint.advance(store, route, now);
            travelling |= node.element.state.paint.active();
            translate |= node
                .element
                .state
                .paint
                .spec(PaintProperty::Translate)
                .is_some();
        }
        if translate || self.paint_folded {
            self.fold_paint_shift();
        }
        self.paint_folded = translate;
        if !travelling {
            for held in std::mem::take(&mut self.held) {
                self.release_held(held, cx);
            }
        }
        if !self.dirty_scopes.is_empty() && self.root.is_some() {
            return true;
        }
        travelling
    }

    /// Fold the translate each node still owes over the declared offset layout already applied.
    ///
    /// Paint and hit testing add `owed` through [`crate::state::OffsetState::total`], so a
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
    pub fn try_render_dirty(&mut self, cx: &mut Cx<'_>) -> DirtyOutcome {
        // The routing queue needs no store: a routed read names its scope without a
        // cell write, so a lane with no signals still serves what it queued.
        let mut dirty = std::mem::take(&mut self.dirty_scopes);
        let full_requested = cx.signals().is_some_and(|store| {
            let mut store = store.borrow_mut();
            dirty.extend(store.take_dirty_scopes());
            store.take_full_build_request()
        });
        if full_requested
            || dirty.contains(&crate::template::ROOT_SCOPE)
            || cx.snapshot_moved(&self.root_reads)
        {
            self.dirty_scopes = dirty;
            return DirtyOutcome::NeedsFull;
        }
        if dirty.is_empty() {
            return DirtyOutcome::Idle;
        }
        if self.root.is_none() {
            return DirtyOutcome::NeedsFull;
        }
        let mut by_path: FastMap<Id, NodeId> = FastMap::default();
        for node in self.arena.iter() {
            if !node.held
                && let Some(path) = node.path
            {
                by_path.insert(path, node.id);
            }
        }
        let Some(targets) = self.minimal_dirty_targets(&dirty, &by_path) else {
            self.dirty_scopes = dirty;
            return DirtyOutcome::NeedsFull;
        };
        if targets.is_empty() {
            return DirtyOutcome::Idle;
        }
        if let Some(store) = cx.signals() {
            store.borrow_mut().clear_subscriptions();
        }
        let mut reuse = FastMap::default();
        for node in self.arena.iter() {
            if !node.held
                && let (Some(path), Some(props)) = (node.path, node.props)
            {
                reuse.insert(
                    path,
                    Reuse {
                        props: Some(props),
                        deps: node.deps.clone(),
                        instance: node.instance.clone(),
                        env: node.build_env.clone(),
                    },
                );
            }
        }
        cx.install_reuse(reuse);
        cx.install_dirty_scopes(dirty.clone());
        cx.begin_signals_build();
        let mut tree = std::mem::take(&mut self.tree);
        let mut stats = RenderStats::default();
        for (node_id, path) in targets {
            let Some((route, position, parent_scope, env, instance)) = self.rebuild_facts(node_id)
            else {
                self.tree = tree;
                cx.clear_reuse();
                self.dirty_scopes = dirty;
                return DirtyOutcome::NeedsFull;
            };
            let Some(template) = instance.rebuild() else {
                self.tree = tree;
                cx.clear_reuse();
                self.dirty_scopes = dirty;
                return DirtyOutcome::NeedsFull;
            };
            debug_assert_eq!(
                crate::template::node_path(
                    parent_scope,
                    template.key(),
                    position as u32,
                    template.template_id(),
                ),
                path
            );
            tree.reset();
            let build = |cx: &mut Cx<'_>| {
                cx.with_scope(parent_scope, |cx| {
                    template.build_at(cx, &mut tree, position as u32)
                })
            };
            let spec = match env {
                Some(env) => cx.with_env(env, build),
                None => build(cx),
            };
            let (updated, _) = self.update_element(node_id, route, spec, &mut tree, cx, &mut stats);
            debug_assert_eq!(updated, node_id, "a rebuilt scope keeps its retained node");
        }
        cx.clear_reuse();
        for instance in std::mem::take(&mut self.mounted) {
            if let Some(hooks) = instance.hooks() {
                hooks.on_mount(cx);
            }
        }
        self.style_pass(cx.style_resolver(), cx);
        self.sync_style_paint();
        if let Some(store) = cx.signals() {
            let mut state = store.borrow_mut();
            state.subscribe_scope(crate::template::ROOT_SCOPE, &self.root_reads);
            for node in self.arena.iter() {
                if !node.held
                    && let Some(path) = node.path
                {
                    state.subscribe_scope(path, &node.deps);
                }
            }
        }
        tree.reset();
        self.tree = tree;
        cx.finish_signals_build();
        self.retain_resources(cx, false);
        DirtyOutcome::Rebuilt
    }

    fn retain_resources(&mut self, cx: &Cx<'_>, full: bool) {
        let mut live: crate::collections::FastSet<Id> =
            self.arena.iter().filter_map(|node| node.path).collect();
        live.insert(crate::template::ROOT_SCOPE);
        cx.retain_resources(&live, full, &mut self.images, &mut self.canvases);
    }

    /// Queue the retained scopes whose own reads this frame answers differently.
    ///
    /// A component that asked about hover, focus or a drag owns that answer the way it owns
    /// a signal read, but the router changes it without a write that could name the scope.
    /// Comparing the recorded answers with the frame's snapshot finds those scopes, so a
    /// pointer move re-declares only the components that asked about it. The merged
    /// subtree readings stay out: an enclosing component that never asked is not rebuilt
    /// because something below it did.
    pub fn queue_routing_dirty(&mut self, cx: &mut Cx<'_>) {
        let mut stale = SmallVec::<[Id; 4]>::new();
        for node in self.arena.iter() {
            if node.held {
                continue;
            }
            let Some(path) = node.path else {
                continue;
            };
            if cx.snapshot_moved(&node.own_deps) {
                stale.push(path);
            }
        }
        self.dirty_scopes.extend(stale);
    }

    /// Run the style pass alone after a provider write or a routing change.
    ///
    /// A provider cell is read after the build and a routed answer reaches the style record
    /// as state, so neither has to declare: the pass re-resolves the records whose inputs
    /// moved, and no component runs.
    pub fn restyle(&mut self, cx: &mut Cx<'_>) -> bool {
        if self.root.is_none() {
            return false;
        }
        self.style_pass(cx.style_resolver(), cx);
        self.sync_style_paint();
        self.retain_resources(cx, false);
        true
    }

    /// The scopes a dirty queue asks to re-declare. `None` asks for the full render
    /// instead, when a dirty scope cannot answer its own view.
    fn minimal_dirty_targets(
        &self,
        dirty: &crate::collections::FastSet<Id>,
        by_path: &FastMap<Id, NodeId>,
    ) -> Option<Vec<(NodeId, Id)>> {
        // Classify first: only a scope that can re-declare itself may be rebuilt, and
        // an ancestor's rebuild already re-declares the scope below it.
        let mut rebuild_paths: crate::collections::FastSet<Id> =
            crate::collections::FastSet::default();
        for path in dirty {
            let node_id = by_path.get(path).copied()?;
            let node = self.arena.get(node_id)?;
            if node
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
            let node_id = by_path.get(path).copied()?;
            let mut ancestor = self.arena.get(node_id)?.parent;
            let mut covered = false;
            while let Some(id) = ancestor {
                let hop = self.arena.get(id)?;
                if hop.path.is_some_and(|path| rebuild_paths.contains(&path)) {
                    covered = true;
                    break;
                }
                ancestor = hop.parent;
            }
            if !covered {
                targets.push((node_id, *path));
            }
        }
        Some(targets)
    }

    /// The facts a local rebuild needs, copied out before the tree is mutated.
    fn rebuild_facts(
        &self,
        id: NodeId,
    ) -> Option<(
        Id,
        usize,
        Id,
        Option<std::sync::Arc<crate::env::Env>>,
        NodeInstance,
    )> {
        let node = self.arena.get(id)?;
        let instance = node.instance.clone()?;
        let parent = node.parent;
        let position = parent
            .and_then(|parent| {
                self.arena
                    .get(parent)
                    .and_then(|node| node.children.iter().position(|child| *child == id))
            })
            .unwrap_or(0);
        let parent_scope = parent
            .and_then(|parent| self.component_scopes(parent).first().copied())
            .unwrap_or(crate::template::ROOT_SCOPE);
        Some((
            node.route,
            position,
            parent_scope,
            node.build_env.clone(),
            instance,
        ))
    }

    /// Build or update the tree from this update's root template.
    ///
    /// The pass counters stay crate-internal: only the tests assert on them.
    pub fn render<T: Template>(&mut self, root: T, cx: &mut Cx<'_>) {
        self.render_with_stats(root, cx);
    }

    pub(crate) fn render_with_stats<T: Template>(
        &mut self,
        root: T,
        cx: &mut Cx<'_>,
    ) -> RenderStats {
        self.root_reads = cx.take_root_signals();
        self.root_reads.extend(cx.take_root_deps());
        let dirty_scopes = cx
            .signals()
            .map(|store| {
                let mut store = store.borrow_mut();
                store.take_full_build_request();
                store.take_dirty_scopes()
            })
            .unwrap_or_default();
        if self.root.is_some() {
            self.dirty_scopes.extend(dirty_scopes);
            // A reused ancestor would hide a queued child whose signal reads it did not own.
            for node in self.arena.iter().filter(|node| !node.held) {
                if node
                    .path
                    .is_some_and(|path| self.dirty_scopes.contains(&path))
                {
                    let mut parent = node.parent;
                    while let Some(ancestor) = parent.and_then(|id| self.arena.get(id)) {
                        if let Some(path) = ancestor.path {
                            self.dirty_scopes.insert(path);
                        }
                        parent = ancestor.parent;
                    }
                }
            }
        }
        if let Some(store) = cx.signals() {
            store.borrow_mut().clear_subscriptions();
        }
        let mut tree = std::mem::take(&mut self.tree);
        tree.reset();
        // A held subtree has left its parent, so its path must not make the build skip:
        // reconcile would find no live candidate to keep.
        let mut reuse = FastMap::default();
        for node in self.arena.iter() {
            if !node.held
                && let (Some(path), Some(props)) = (node.path, node.props)
            {
                reuse.insert(
                    path,
                    Reuse {
                        props: Some(props),
                        deps: node.deps.clone(),
                        instance: node.instance.clone(),
                        env: node.build_env.clone(),
                    },
                );
            }
        }
        cx.install_reuse(reuse);
        cx.install_dirty_scopes(std::mem::take(&mut self.dirty_scopes));
        cx.begin_signals_build();
        let spec_root = root.build(cx, &mut tree);
        cx.clear_reuse();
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
                    self.retire(current, &mut stats);
                    self.root = Some(
                        self.insert_element(None, route, spec_root, &mut tree, cx, &mut stats),
                    );
                }
            }
        }
        for instance in std::mem::take(&mut self.mounted) {
            if let Some(hooks) = instance.hooks() {
                hooks.on_mount(cx);
            }
        }
        self.style_pass(cx.style_resolver(), cx);
        self.sync_style_paint();
        if let Some(store) = cx.signals() {
            let mut state = store.borrow_mut();
            state.subscribe_scope(crate::template::ROOT_SCOPE, &self.root_reads);
            for node in self.arena.iter() {
                if node.held {
                    continue;
                }
                if let Some(path) = node.path {
                    state.subscribe_scope(path, &node.deps);
                }
            }
        }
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
            parent,
            route,
            key: declare.key,
            template: declare.template,
            element: declare.element,
            handlers: declare.handlers,
            style: declare.style,
            decl: declare.decl,
            stylesheet: declare.stylesheet,
            path: declare.path,
            props: declare.props,
            instance: declare.instance,
            deps: declare.deps,
            own_deps: declare.own_deps,
            env: declare.env,
            build_env: declare.build_env,
        });
        // A mount starts at what its declaration states: nothing travels in.
        if let Some(node) = self.arena.get_mut(id) {
            let declared = node.element.declared_paint();
            let offset = node.element.declared_offset();
            node.element.state.paint = PaintState::at(declared);
            node.element.state.offsets.local = offset;
        }
        stats.mounted += 1;
        self.style_mounts.push(id);
        self.reconcile_children(id, tree, &declare.children, cx, stats);
        if let Some(instance) = self.arena.get(id).and_then(|node| node.instance.clone()) {
            self.mounted.push(instance);
        }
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
        let identity = Identity::of_tree(tree, spec_id);
        let same = self
            .arena
            .get(id)
            .map(Identity::of_node)
            .is_some_and(|current| current == identity);
        if !same {
            let parent = self.arena.get(id).and_then(|node| node.parent);
            self.retire(id, stats);
            return (
                self.insert_element(parent, route, spec_id, tree, cx, stats),
                true,
            );
        }

        if tree.is_reused(spec_id) {
            // The oracle keyed the skip by this node's declaration path; a match here
            // means the retained node was declared at that same path.
            debug_assert_eq!(
                tree.path_of(spec_id),
                self.arena.get(id).and_then(|n| n.path)
            );
            stats.skipped += 1;
            return (id, false);
        }

        let changed = self.diff_declare(id, spec_id, tree, cx, stats);
        (id, changed)
    }

    fn diff_declare(
        &mut self,
        id: NodeId,
        spec_id: ElementId,
        tree: &mut ElementTree,
        cx: &mut Cx<'_>,
        stats: &mut RenderStats,
    ) -> bool {
        let declare = tree.take_declare(spec_id);

        let mut changed = false;
        let mut snapped: SmallVec<[PaintProperty; 5]> = SmallVec::new();
        if let Some(node) = self.arena.get_mut(id) {
            debug_assert_eq!(node.template, declare.template);
            debug_assert_eq!(node.key, declare.key);
            // Handlers are behaviour, never data: they are installed every pass and must
            // not count as a change, or a fresh closure would stop every subtree skip.
            node.handlers = declare.handlers;
            node.path = declare.path;
            node.props = declare.props;
            node.instance = declare.instance;
            node.deps = declare.deps;
            node.own_deps = declare.own_deps;
            node.build_env = declare.build_env;
            if node.env.as_ref().map(std::sync::Arc::as_ptr)
                != declare.env.as_ref().map(std::sync::Arc::as_ptr)
            {
                node.env = declare.env;
                node.restyle = crate::style::Restyle::Match;
                changed = true;
            }
            // A changed fact or subtree stylesheet can change a descendant selector.
            if node.style != declare.style {
                node.style = declare.style;
                node.restyle = crate::style::Restyle::Match;
                changed = true;
            }
            if node.stylesheet != declare.stylesheet {
                node.stylesheet = declare.stylesheet;
                node.restyle = crate::style::Restyle::Match;
                changed = true;
            }
            if node.decl != declare.decl {
                node.decl = declare.decl;
                node.restyle = node.restyle.max(crate::style::Restyle::Lower);
                changed = true;
            }

            let new = declare.element;
            // The style pass folds these declarations over the base; only a node with
            // neither is finished here.
            let folds = node.style_record.is_some() || node.decl.is_some();
            let element = &mut node.element;
            // Compare the fresh declaration against the builder's previous one, not the
            // sheet-folded result: folding runs after this pass, so the folded values are
            // not what the declaration stated.
            let layout_moved = new.layout != element.inline_layout;
            let offset_moved = new.layout.offset != element.inline_layout.offset;
            let visual_moved = new.paint != element.inline_paint || offset_moved;
            // The declaration states the target: a property with a clock travels from
            // what is on screen, one without lands at once, as the element tree does.
            let declared = new.declared_paint();
            let transitions = new.declared_transitions();
            let content_changed = install(&mut element.content, new.content);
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
                        Some(spec) => element.state.paint.retarget(property, &declared, spec),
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
            if layout_moved || content_changed {
                element.state.layout.dirty = true;
                changed = true;
            }
            if layout_moved || visual_moved || interaction_moved || content_changed {
                node.restyle = node.restyle.max(crate::style::Restyle::Lower);
            }
        }
        if !snapped.is_empty()
            && let Some(route) = self.arena.get(id).map(|node| node.route)
        {
            // The spec is gone, so the stored leg is stale: the next advance drops it.
            for property in snapped {
                self.paint_resets.push((route, property));
            }
        }

        if self.reconcile_children(id, tree, &declare.children, cx, stats) {
            changed = true;
        }
        if changed {
            stats.updated += 1;
            self.mark_dirty_up(id);
        }
        changed
    }

    /// Resolve the styles this pass needs and lower them, in one walk.
    ///
    /// A node keeps the style it resolved and the parent snapshot it read, so an
    /// element whose facts, routed state, parent snapshot, sheet set, provider values
    /// and viewport are unchanged keeps its lowered groups without a selector match.
    fn style_pass(&mut self, resolver: Option<&dyn crate::style::StyleResolver>, cx: &Cx<'_>) {
        use crate::signal::SignalStamp;
        use crate::style::{Restyle, StyleInput, StyleNode, StyleRecord};
        use crate::view::WidgetState;

        // Every path that runs the pass reads the pending provider values, so the
        // request is satisfied here; leaving it set would ask for another frame forever.
        if let Some(store) = cx.signals() {
            store.borrow_mut().take_style_changed();
        }
        let Some(root) = self.root else {
            return;
        };
        // These reads belong to the style records, not to the app's root function.
        let was_muted = cx.mute();
        let viewport = crate::geom::Size::new(cx.width() as f32, cx.height() as f32);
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

        // Ancestors of the element being styled, root first. An entry is pushed after
        // the element is styled, because it is an ancestor to its children, not itself.
        let mut ancestry: Vec<StyleNode> = Vec::new();
        let mut environments: Vec<Option<std::sync::Arc<crate::env::Env>>> = Vec::new();
        // (node, exiting, an ancestor's rematch reaches this subtree)
        let mut stack: Vec<(NodeId, bool, bool)> = vec![(root, false, all)];
        while let Some((id, exiting, dirty)) = stack.pop() {
            if exiting {
                ancestry.pop();
                environments.pop();
                continue;
            }
            let Some(node) = self.arena.get(id) else {
                continue;
            };
            let children = node.children.clone();
            let route = node.route;
            let interaction = node.element.interaction.disabled;
            let parent = node.parent;
            let inline = node.decl.clone();
            let facts = node.style.clone().unwrap_or_default();
            let mark = node.restyle;
            let inherited_env = environments.last().cloned().flatten();
            let env = node
                .env
                .clone()
                .or(inherited_env)
                .or_else(|| root_env.clone());
            let state = WidgetState {
                hovered: cx.hovered_within(route) || cx.hovered() == Some(route),
                pressed: cx.pressed_within(route) || cx.pressed() == Some(route),
                focused: cx.focused() == Some(route),
                focus_visible: cx.focus_visible() && cx.focused() == Some(route),
                disabled: cx.is_disabled(route)
                    || interaction
                    || inline
                        .as_ref()
                        .and_then(|decl| decl.disabled)
                        .unwrap_or(false),
                selected: inline
                    .as_ref()
                    .and_then(|decl| decl.selected)
                    .unwrap_or(false),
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
                || mark == Restyle::Match;
            let reuse = !match_needed && mark == Restyle::None;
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
            // A fact, state or provider value a descendant selector may name forces
            // the subtree to rematch; a moved parent snapshot only makes each child
            // cascade again.
            let subtree =
                dirty || all || state_changed || providers_changed || mark == Restyle::Match;

            if !reuse {
                let (resolved, sink, providers) = if match_needed {
                    let mut sink = crate::style::StyleSink::default();
                    let mut reads: Vec<SignalStamp> = Vec::new();
                    let resolved = resolver.map(|resolver| {
                        let input = StyleInput {
                            facts: &facts,
                            state,
                            env: env.as_ref(),
                            ancestry: &ancestry,
                            reads: &mut reads,
                            viewport,
                            parent: parent_snapshot.as_ref(),
                        };
                        resolver.style(input, &mut sink)
                    });
                    (resolved, sink, reads.into())
                } else {
                    (
                        record_resolved,
                        record_lowered.unwrap_or_else(crate::style::StyleSink::default),
                        record_providers.unwrap_or_default(),
                    )
                };
                let mut layout_moved = false;
                let mut metrics_moved = false;
                if let Some(element) = self.arena.get_mut(id).map(|node| &mut node.element) {
                    // Rebuild from the builder's groups, then lower: a value the sheet
                    // stopped stating leaves nothing behind, and the inline declaration
                    // writes last.
                    let before = element.layout.clone();
                    element.reset_to_inline();
                    crate::style::lower(element, &sink);
                    if let Some(inline) = &inline {
                        apply_view_decl(element, inline);
                    }
                    layout_moved = element.layout != before;
                    metrics_moved = element.settle_content(sink.ink, inline.as_ref());
                }
                if layout_moved || metrics_moved {
                    self.mark_dirty_up(id);
                }
                if let Some(slot) = self.arena.get_mut(id) {
                    slot.style_record = resolved.map(|resolved| StyleRecord {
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
            }
            ancestry.push(StyleNode { facts, state });
            environments.push(env);
            stack.push((id, true, subtree));
            for child in children.into_iter().rev() {
                stack.push((child, false, subtree));
            }
        }
        cx.unmute(was_muted);
    }

    /// Retarget paint after the style pass, which runs after the ordinary element diff.
    fn sync_style_paint(&mut self) {
        for id in std::mem::take(&mut self.style_mounts) {
            if let Some(node) = self.arena.get_mut(id) {
                let declared = node.element.declared_paint();
                let offset = node.element.declared_offset();
                node.element.state.paint = PaintState::at(declared);
                node.element.state.offsets.local = offset;
            }
        }
        let mut snapped: SmallVec<[(Id, PaintProperty); 5]> = SmallVec::new();
        for node in self.arena.iter_mut() {
            let declared = node.element.declared_paint();
            let transitions = node.element.declared_transitions();
            for property in PaintProperty::ALL {
                if !property.differs(&node.element.state.paint.target, &declared) {
                    continue;
                }
                match transitions.get(property) {
                    Some(spec) => node.element.state.paint.retarget(property, &declared, spec),
                    None => {
                        property.assign(&mut node.element.state.paint.current, &declared);
                        property.assign(&mut node.element.state.paint.target, &declared);
                        if node.element.state.paint.spec(property).is_some() {
                            node.element.state.paint.set_spec(property, None);
                            snapped.push((node.route, property));
                        }
                    }
                }
            }
        }
        self.paint_resets.extend(snapped);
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
            match node.key {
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
            let route = child_route(parent_route, identity, position as u32);
            let candidate = match identity.key {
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
                    self.retire(candidate, stats);
                    self.insert_element(Some(parent), route, spec_id, tree, cx, stats)
                }
                None => self.insert_element(Some(parent), route, spec_id, tree, cx, stats),
            };
            new_children.push(child);
        }

        for (_, child) in keyed.drain() {
            self.retire(child, stats);
        }
        for child in unkeyed.drain(..) {
            self.retire(child, stats);
        }

        if old_children != new_children {
            changed = true;
        }
        self.arena.set_children(parent, new_children);
        if changed {
            self.mark_dirty_up(parent);
        }
        changed
    }

    fn retire(&mut self, id: NodeId, stats: &mut RenderStats) {
        let parent = self.arena.get(id).and_then(|node| node.parent);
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
            self.held.push(id);
            stats.retired += 1;
        }
    }
}

impl Default for Reconciler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::anim::AnimStore;
    use crate::content::Paragraph;
    use crate::element::{div, text};
    use crate::template::Children;

    fn with_cx<R>(f: impl FnOnce(&mut Cx<'_>) -> R) -> R {
        let mut store = AnimStore::new();
        let mut cx = Cx::new(&mut store, 0, 400, 200, 0.0, 0.0, 1.0, None);
        f(&mut cx)
    }

    fn paragraph(node: &Node) -> &Paragraph {
        let content: &dyn std::any::Any = node.element.content.as_deref().expect("content");
        content.downcast_ref::<Paragraph>().expect("paragraph")
    }

    fn body(node: &Node) -> String {
        paragraph(node).block().flatten().0
    }

    struct Column {
        text: &'static str,
    }

    impl Template for Column {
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

    impl Template for ChildrenHost {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().declare(cx, tree);
            for child in self.children.build(cx, tree) {
                tree.child(root, child);
            }
            root
        }
    }

    struct KeyedText {
        key: Id,
        body: &'static str,
    }

    impl Template for KeyedText {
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

    impl Template for KeyedHost {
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

    impl Template for LeafRow {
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

    impl Template for TypeSwitch {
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

    impl Template for ScopeProbe {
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
        let mut children = Children::new();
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
            let rect = crate::geom::Rect::new(1.0, 2.0, 3.0, 4.0);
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
                crate::geom::Rect::ZERO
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

            assert!(reconciler.release_held(old, cx));
            assert!(reconciler.node(old).is_none());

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
        });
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

    struct Handled {
        stamp: u32,
        log: Rc<RefCell<Vec<u32>>>,
    }

    impl Template for Handled {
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
        use crate::event::{Event, PointerButton};
        use crate::handlers::{EventCtx, EventKind};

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
                pos: crate::geom::Point::ZERO,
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
        count: crate::signal::Signal<i32>,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Template for Skippable {
        fn props_fingerprint(&self) -> Option<u64> {
            Some(crate::template::props_hash(&self.value))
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
        count: crate::signal::Signal<i32>,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Template for SkippableHost {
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
        use crate::event::{Event, PointerButton};
        use crate::handlers::{EventCtx, EventKind};
        use crate::signal::{Signal, SignalStore};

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
                pos: crate::geom::Point::ZERO,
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

    /// A reactive leaf owns the signals it reads: a write rebuilds only the leaf's
    /// scope, and the component that declared it does not run again.
    #[test]
    fn a_signal_write_rebuilds_only_the_leaf_that_read_it() {
        use crate::signal::{Signal, SignalStore};
        use crate::view::{View, view_template};

        struct Host {
            count: Signal<i32>,
            log: Rc<RefCell<Vec<&'static str>>>,
        }

        impl Template for Host {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                self.log.borrow_mut().push("host");
                let root = div().declare(cx, tree);
                let count = self.count;
                let log = Rc::clone(&self.log);
                let leaf = view_template(View::reactive(move |_cx| {
                    log.borrow_mut().push("leaf");
                    View::text(format!("{}", count.get()))
                }))
                .build_at(cx, tree, 0);
                tree.child(root, leaf);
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
                reconciler.try_render_dirty(cx),
                DirtyOutcome::Rebuilt,
                "the write reached a scope that can rebuild itself"
            );
            assert_eq!(
                *log.borrow(),
                ["host", "leaf", "leaf"],
                "the leaf ran again; the host that declared it did not"
            );

            // The rebuilt leaf is still subscribed, so the next write reaches it too.
            count.set(2);
            assert_eq!(reconciler.try_render_dirty(cx), DirtyOutcome::Rebuilt);
            assert_eq!(*log.borrow(), ["host", "leaf", "leaf", "leaf"]);
        });
    }

    /// A provider write names the records that read that cell, not the window.
    #[test]
    fn a_provider_write_restyles_only_its_readers() {
        use crate::signal::{Signal, SignalStore};
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{Provider, ThemePreference, View, ViewBuilder, view_template};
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
                view_template(
                    View::row()
                        .child(View::text("outside"))
                        .child(
                            View::provide(Provider::Theme(theme.clone()))
                                .child(View::text("inside")),
                        )
                        .into(),
                )
            };

            reconciler.render(build(), cx);
            assert_eq!(reads.get(), 1, "one element sees the provider");

            theme.set(ThemePreference::Dark);
            assert!(
                store.borrow().style_changed(),
                "a provider write requests a frame that only styles"
            );
            assert_eq!(
                reconciler.try_render_dirty(cx),
                DirtyOutcome::Idle,
                "no scope reads the provider, so nothing re-declares"
            );
            assert!(reconciler.restyle(cx), "the frame owes one style pass");
            assert_eq!(
                reads.get(),
                2,
                "the write restyled the reader and nothing outside it"
            );
            assert!(
                !store.borrow().style_changed(),
                "the pass consumed the request"
            );
        });
    }

    /// A provider value is read by the style pass, not by the tree: writing the
    /// provider's signal re-resolves styles and runs no component.
    #[test]
    fn a_provider_write_resolves_styles_without_running_a_scope() {
        use crate::signal::{Signal, SignalStore};
        use crate::style::StyleResolver;
        use crate::view::{Component, Provider, ThemePreference, View, ViewBuilder, view_template};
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

        impl Template for Host {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                self.log.borrow_mut().push("host");
                let root = div().declare(cx, tree);
                let inside = View::provide(Provider::Theme(self.theme))
                    .child(Tinted {
                        log: Rc::clone(&self.log),
                    })
                    .into();
                let inside = view_template(inside).build_at(cx, tree, 0);
                tree.child(root, inside);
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
                store.borrow().style_changed(),
                "the provider is a style source, so the store flags the write"
            );
            assert_eq!(
                reconciler.try_render_dirty(cx),
                DirtyOutcome::Idle,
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
        use crate::signal::SignalStore;
        use crate::view::{Component, View, ViewBuilder, view_template};

        struct Hovers {
            log: Rc<RefCell<Vec<bool>>>,
        }

        impl PartialEq for Hovers {
            fn eq(&self, other: &Self) -> bool {
                Rc::ptr_eq(&self.log, &other.log)
            }
        }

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
                view_template(
                    View::row()
                        .child(Hovers {
                            log: Rc::clone(&hovered),
                        })
                        .child(Still {
                            log: Rc::clone(&still),
                        })
                        .into(),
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

            reconciler.queue_routing_dirty(cx);
            assert_eq!(
                reconciler.try_render_dirty(cx),
                DirtyOutcome::Rebuilt,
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
            reconciler.queue_routing_dirty(cx);
            assert_eq!(
                reconciler.try_render_dirty(cx),
                DirtyOutcome::Idle,
                "the move is settled"
            );
        });
    }

    #[test]
    fn a_styled_component_keeps_its_wrapper_when_rebuilt() {
        use crate::signal::SignalStore;
        use crate::view::{Component, View, ViewBuilder, view_template};
        #[derive(PartialEq)]
        struct Body(crate::Signal<bool>);
        impl Component for Body {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                let _ = cx;
                View::text(if self.0.get() { "on" } else { "off" })
            }
        }
        with_cx(|cx| {
            cx.attach_signals(SignalStore::shared());
            let state = crate::Signal::new(cx.signals().unwrap(), Id::str("body"), || false);
            let build = |class| {
                view_template(
                    View::from(Body(state.clone()))
                        .class(class)
                        .background(crate::geom::Color::rgb(0.2, 0.3, 0.4))
                        .style("text { color: red; }")
                        .into(),
                )
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build("first"), cx);
            let root = reconciler.root().unwrap();
            let before = reconciler.node(root).unwrap();
            let style = before.style.clone();
            let decl = before.decl.clone();
            let sheet = before.stylesheet.clone();
            assert_eq!(reconciler.render_with_stats(build("first"), cx).skipped, 1);
            state.set(true);
            assert_eq!(reconciler.try_render_dirty(cx), DirtyOutcome::Rebuilt);
            let after = reconciler.node(root).unwrap();
            assert_eq!(
                (&after.style, &after.decl, &after.stylesheet),
                (&style, &decl, &sheet)
            );
            let env = after.env.as_ref().unwrap();
            assert!(env.parent().is_none(), "重建不能重复叠加 builder sheet");
            reconciler.render(build("second"), cx);
            assert_ne!(reconciler.node(root).unwrap().style, style);
        });
    }

    #[test]
    fn resources_follow_retained_scope_lifetimes() {
        use crate::signal::SignalStore;
        use crate::view::{Component, View, ViewBuilder, view_template};
        #[derive(PartialEq)]
        struct Body(crate::Signal<bool>, u64);
        impl Component for Body {
            fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
                if self.0.get() {
                    cx.canvas(crate::draw::Canvas {
                        id: crate::draw::CanvasId(self.1),
                        size: (1, 1),
                        version: 1,
                        list: crate::draw::DrawList::default(),
                    });
                }
                View::text("body")
            }
        }
        with_cx(|cx| {
            cx.attach_signals(SignalStore::shared());
            let a = crate::Signal::new(cx.signals().unwrap(), Id::str("a"), || true);
            let b = crate::Signal::new(cx.signals().unwrap(), Id::str("b"), || true);
            let build = || {
                view_template(
                    View::row()
                        .child(Body(a.clone(), 1))
                        .child(Body(b.clone(), 2))
                        .into(),
                )
            };
            let mut reconciler = Reconciler::new();
            reconciler.render(build(), cx);
            assert_eq!(cx.take_canvas_requests().len(), 2);
            reconciler.render(build(), cx);
            assert_eq!(cx.take_canvas_requests().len(), 2, "复用子树仍输出资源");
            a.set(false);
            assert_eq!(reconciler.try_render_dirty(cx), DirtyOutcome::Rebuilt);
            let canvases = cx.take_canvas_requests();
            assert_eq!(
                canvases
                    .iter()
                    .map(|canvas| canvas.id.0)
                    .collect::<Vec<_>>(),
                [2]
            );
            reconciler.render(view_template(View::empty()), cx);
            while let Some(held) = reconciler.held().first().copied() {
                reconciler.release_held(held, cx);
            }
            reconciler.restyle(cx);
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
            reconciler.queue_routing_dirty(cx);
            assert_eq!(
                reconciler.try_render_dirty(cx),
                DirtyOutcome::NeedsFull,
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

        impl Component for Body {
            fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
                View::text("body")
            }
        }

        let store = crate::signal::SignalStore::shared();
        let value = crate::Signal::new(&store, Id::str("root-value"), || 0);
        let mut reconciler = Reconciler::new();
        with_cx(|cx| {
            cx.attach_signals(Rc::clone(&store));
            let _ = value.get();
            let _ = cx.hovered();
            reconciler.render(crate::view::view_template(Body.into()), cx);
        });

        value.set(1);
        with_cx(|cx| {
            cx.attach_signals(Rc::clone(&store));
            assert_eq!(reconciler.try_render_dirty(cx), DirtyOutcome::NeedsFull);
            let _ = value.get();
            let _ = cx.hovered();
            reconciler.render(crate::view::view_template(Body.into()), cx);
        });

        with_cx(|cx| {
            cx.attach_signals(store);
            cx.route(crate::cx::Routing {
                hovered: Some(Id::str("hover")),
                ..Default::default()
            });
            reconciler.queue_routing_dirty(cx);
            assert_eq!(reconciler.try_render_dirty(cx), DirtyOutcome::NeedsFull);
        });
    }

    /// Reads its component's routed state and records which branch it declared.
    struct RoutedReads {
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Template for RoutedReads {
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
        use crate::view::{View, ViewBuilder, view_template};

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
                Rc::new(input.ancestry.len() as u64 + 1)
            }
        }

        let seen = Rc::new(RefCell::new(Vec::new()));
        with_cx(|cx| {
            cx.attach_style_resolver(Some(Rc::new(Depths(Rc::clone(&seen)))), None);
            let mut reconciler = Reconciler::new();
            reconciler.render(
                view_template(
                    View::row()
                        .child(View::row().child(View::text("leaf")))
                        .into(),
                ),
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
        use crate::geom::Color;
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{Class, View, ViewBuilder, view_template};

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
                let lit = input.facts.classes.contains(&Class::str("tinted"));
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
            let plain = || view_template(View::row().child(View::text("leaf")).into());
            let tinted =
                || view_template(View::row().class("tinted").child(View::text("leaf")).into());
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
        use crate::geom::Color;
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{View, ViewBuilder, view_template};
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

        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        with_cx(|cx| {
            let calls = Rc::new(Cell::new(0));
            cx.attach_style_resolver(Some(Rc::new(Count(Rc::clone(&calls)))), None);
            let mut reconciler = Reconciler::new();
            let build = |color| {
                view_template(
                    View::row()
                        .background(color)
                        .child(View::text("leaf"))
                        .into(),
                )
            };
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
        });
    }

    #[test]
    fn a_hover_move_between_siblings_leaves_the_other_subtree_alone() {
        use crate::cx::Routing;
        use crate::style::{StyleResolver, StyleSink};
        use crate::view::{View, ViewBuilder, view_template};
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
                view_template(
                    View::row()
                        .child(branch("a"))
                        .child(branch("b"))
                        .child(branch("c"))
                        .into(),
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
    fn a_style_pass_lands_before_inline_declarations() {
        use crate::geom::Color;
        use crate::style::StyleResolver;
        use crate::view::{Role, View, ViewBuilder, view_template};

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
                if input.facts.role == Some(Role::BUTTON) {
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
            view_template(View::row().role(Role::BUTTON).background(red).into()),
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        let node = reconciler.node(root).expect("node");
        assert_eq!(
            node.element.layout.box_model.padding,
            crate::Insets::all(4.0)
        );
        let fill = node
            .element
            .paint
            .shapes
            .iter()
            .find_map(|shape| match shape {
                crate::draw::Shape::Box { fill, .. } => Some(*fill),
                _ => None,
            })
            .expect("box fill");
        assert_eq!(fill, red, "inline declarations win over the sheet");
    }

    #[test]
    fn a_signal_is_scoped_by_declaration_path_and_part() {
        let store = crate::signal::SignalStore::shared();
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
        assert!(store.borrow_mut().take_changed());
    }
}
