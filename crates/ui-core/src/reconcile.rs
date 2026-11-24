//! The element reconciler: frame declarations in, retained elements out.
//!
//! One walk handles both modes. A declaration replaces its groups and diffs its content;
//! a reused node updates its retained state and returns its own patch. Identity is
//! `(parent, key, template type)`; a removed subtree stays in the arena as `held`
//! until its exit leg is released.

use std::collections::VecDeque;

use smallvec::SmallVec;

use crate::anim::AnimStore;
use crate::collections::FastMap;
use crate::content::install;
use crate::cx::{Cx, Reuse};
use crate::geom::Point;
use crate::id::{Id, NodeId};
use crate::paint::{PaintProperty, PaintState};
use crate::template::{
    ElementArena, ElementId, ElementTree, Node, NodeInit, Template, TemplateId, node_path,
};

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
    held: Vec<NodeId>,
    /// Properties a snap cleared this pass; their stored legs go on the next advance.
    paint_resets: Vec<(Id, PaintProperty)>,
    /// The last advance folded a translate, so one more fold is owed when it lands.
    paint_folded: bool,
    /// Reused between renders so a frame does not reallocate the declaration arena.
    tree: ElementTree,
}

impl Reconciler {
    pub fn new() -> Self {
        Self {
            arena: ElementArena::new(),
            root: None,
            held: Vec::new(),
            paint_resets: Vec::new(),
            paint_folded: false,
            tree: ElementTree::new(),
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
    ///
    /// Only the tests release a held subtree so far; the exit leg itself is not wired.
    #[cfg(test)]
    pub(crate) fn held(&self) -> &[NodeId] {
        &self.held
    }

    /// Drop a held subtree now; returns whether it was held.
    #[cfg(test)]
    pub(crate) fn release_held(&mut self, id: NodeId) -> bool {
        let Some(index) = self.held.iter().position(|held| *held == id) else {
            return false;
        };
        self.held.remove(index);
        self.forget_paint_in(id);
        self.arena.remove_subtree(id) > 0
    }

    /// Queue the paint legs of a subtree that will never advance again.
    ///
    /// A route can come back on a different node; a stale leg would then be the
    /// value the new node's first transition travels from.
    #[cfg(test)]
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
    pub fn advance_paint(&mut self, store: &mut AnimStore, now: f64) -> bool {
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
                    },
                );
            }
        }
        cx.install_reuse(reuse);
        let spec_root = root.build(cx, &mut tree);
        cx.clear_reuse();
        tree.set_root(spec_root);

        let identity = Identity::of_tree(&tree, spec_root);
        let route = root_route(identity);
        let mut stats = RenderStats::default();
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
                    self.root =
                        Some(self.insert_element(None, route, spec_root, &mut tree, cx, &mut stats));
                }
            }
        }
        tree.reset();
        self.tree = tree;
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
            path: declare.path,
            props: declare.props,
            deps: declare.deps,
        });
        // A mount starts at what its declaration states: nothing travels in.
        if let Some(node) = self.arena.get_mut(id) {
            let declared = node.element.declared_paint();
            let offset = node.element.declared_offset();
            node.element.state.paint = PaintState::at(declared);
            node.element.state.offsets.local = offset;
        }
        stats.mounted += 1;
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
            debug_assert_eq!(tree.path_of(spec_id), self.arena.get(id).and_then(|n| n.path));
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
            node.deps = declare.deps;

            let new = declare.element;
            let element = &mut node.element;
            let layout_moved = new.layout != element.layout;
            let offset_moved = new.layout.offset != element.layout.offset;
            let visual_moved = new.paint != element.paint || offset_moved;
            // The declaration states the target: a property with a clock travels from
            // what is on screen, one without lands at once, as the element tree does.
            let declared = new.declared_paint();
            let transitions = new.declared_transitions();
            let content_changed = install(&mut element.content, new.content);
            element.layout = new.layout;
            element.paint = new.paint;
            element.interaction = new.interaction;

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
                element.state.offsets.local = element.layout.offset;
            }
            if layout_moved || content_changed {
                element.state.layout.dirty = true;
                changed = true;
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

            assert!(reconciler.release_held(old));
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
