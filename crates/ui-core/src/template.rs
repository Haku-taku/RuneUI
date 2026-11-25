//! Typed templates and the retained element arena.
//!
//! A template declares one element and its children; the engine owns the elements.
//! Application code builds templates, keys and surface data, never engine state.

use std::any::TypeId;

use smallvec::SmallVec;

use crate::cx::Cx;
use crate::element::Element;
use crate::handlers::Handlers;
use crate::id::{Id, NodeId};
use crate::memo::Dep;

/// The declaration path a root template is built under.
pub(crate) const ROOT_SCOPE: Id = Id::str("ui-root");

/// A stable identity for one component type.
///
/// The id is the Rust type, so two instances of the same component keep state
/// when a parent rebuilds. A component whose identity is not its type overrides
/// the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TemplateId(TypeId);

impl TemplateId {
    pub fn of<T: 'static + ?Sized>() -> Self {
        Self(TypeId::of::<T>())
    }
}

/// One element's slot in a frame declaration tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ElementId(u32);

impl ElementId {
    fn new(index: usize) -> Self {
        Self(index as u32)
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// One element in a frame declaration tree.
///
/// A declaration carries its element and child ids; its subtree is rebuilt by the
/// declarer. The reconciler consumes the element once per pass and keeps it on the
/// retained node.
struct TreeNode {
    template: TemplateId,
    key: Option<Id>,
    /// Taken by the one reconcile pass; a second take is a component bug.
    element: Option<Element>,
    children: SmallVec<[ElementId; 4]>,
    /// Installed fresh every declare and never compared; see [`Handlers`].
    handlers: Handlers,
    /// The declaration path of the component whose `build` produced this node.
    path: Option<Id>,
    props: Option<u64>,
    /// The component value whose build produced this node.
    instance: Option<NodeInstance>,
    /// Everything this component and its descendants read while declaring.
    deps: Vec<Dep>,
    /// What this component's own `declare` read, as opposed to its subtree.
    own_deps: Vec<Dep>,
    /// The inherited context captured where this node was declared.
    env: Option<std::sync::Arc<crate::env::Env>>,
    build_env: Option<std::sync::Arc<crate::env::Env>>,
    /// Selectors this node exposes to the style resolve pass.
    style: Option<crate::view::StyleFacts>,
    /// Inline declarations from the view builder.
    decl: Option<crate::view::Decl>,
    /// Subtree stylesheet installed by the view builder.
    stylesheet: Option<crate::view::StyleEnv>,
    /// The build kept the retained subtree and has no declaration for this node.
    reused: bool,
}

/// The frame-scoped declaration tree.
///
/// Nodes are stored in an index arena, so a child list costs a `SmallVec` of
/// ids rather than a boxed tree. The tree is consumed by one reconcile pass and
/// dropped with the frame.
pub struct ElementTree {
    nodes: Vec<TreeNode>,
    roots: SmallVec<[ElementId; 4]>,
}

impl ElementTree {
    pub(crate) fn new() -> Self {
        Self {
            nodes: Vec::new(),
            roots: SmallVec::new(),
        }
    }

    /// Empty the tree for the next build, keeping its allocation.
    pub(crate) fn reset(&mut self) {
        self.nodes.clear();
        self.roots.clear();
    }

    /// Add a declaration node and return its id.
    pub fn declare(
        &mut self,
        template: TemplateId,
        key: Option<Id>,
        element: Element,
    ) -> ElementId {
        let id = ElementId::new(self.nodes.len());
        self.nodes.push(TreeNode {
            template,
            key,
            element: Some(element),
            children: SmallVec::new(),
            handlers: Handlers::default(),
            path: None,
            props: None,
            instance: None,
            deps: Vec::new(),
            own_deps: Vec::new(),
            env: None,
            build_env: None,
            style: None,
            decl: None,
            stylesheet: None,
            reused: false,
        });
        id
    }

    /// Record that the build kept this component's retained subtree.
    fn declare_reused(&mut self, template: TemplateId, key: Option<Id>, path: Id) -> ElementId {
        let id = ElementId::new(self.nodes.len());
        self.nodes.push(TreeNode {
            template,
            key,
            element: None,
            children: SmallVec::new(),
            handlers: Handlers::default(),
            path: Some(path),
            props: None,
            instance: None,
            deps: Vec::new(),
            own_deps: Vec::new(),
            env: None,
            build_env: None,
            style: None,
            decl: None,
            stylesheet: None,
            reused: true,
        });
        id
    }

    /// Attach the component bookkeeping the reconciler persists on the node.
    fn set_component(
        &mut self,
        id: ElementId,
        path: Id,
        props: Option<u64>,
        deps: Vec<Dep>,
        own_deps: Vec<Dep>,
    ) {
        let node = self.node_mut(id);
        node.path = Some(path);
        node.props = props;
        node.deps = deps;
        node.own_deps = own_deps;
    }

    /// Start a declaration root; `build` stamps its template type and key.
    ///
    /// Only a template's root may be created this way: identity is what the
    /// wrapper stamps, and a second unstamped node would collide.
    pub fn declare_root(&mut self, element: Element) -> ElementId {
        self.declare(TemplateId::of::<()>(), None, element)
    }

    /// Attach `child` to a declaration parent.
    pub(crate) fn child(&mut self, parent: ElementId, child: ElementId) {
        self.node_mut(parent).children.push(child);
    }

    pub(crate) fn set_instance(&mut self, id: ElementId, value: NodeInstance) {
        self.node_mut(id).instance = Some(value);
    }

    /// Attach `env` unless the declaration already did.
    ///
    /// A transparent wrapper that installs an inherited layer records it here; the
    /// builder's own sheet layer, installed deeper, is more specific and stays.
    pub(crate) fn set_env_if_absent(
        &mut self,
        id: ElementId,
        env: Option<std::sync::Arc<crate::env::Env>>,
    ) {
        let node = self.node_mut(id);
        if node.env.is_none() {
            node.env = env;
        }
    }

    /// Attach a styling identity to a declared node.
    pub fn set_style(
        &mut self,
        id: ElementId,
        style: Option<crate::view::StyleFacts>,
        decl: Option<crate::view::Decl>,
        stylesheet: Option<crate::view::StyleEnv>,
    ) {
        let node = self.node_mut(id);
        if style.is_some() {
            node.style = style;
        }
        if decl.is_some() {
            node.decl = decl;
        }
        node.stylesheet = stylesheet;
    }

    /// The view declaration carried by this node.
    pub fn style(&self, id: ElementId) -> Option<&crate::view::StyleFacts> {
        self.node(id).style.as_ref()
    }

    /// Attach several children in order.
    pub fn children(&mut self, parent: ElementId, children: impl IntoIterator<Item = ElementId>) {
        for child in children {
            self.child(parent, child);
        }
    }

    /// Install one handler on a declared node, declaring what the node must sense.
    ///
    /// A node with a handler but no sense never hears its gesture: hit testing skips it.
    /// The dedicated methods set the same bits, so both paths route alike.
    pub fn on(
        &mut self,
        id: ElementId,
        kind: crate::handlers::EventKind,
        action: crate::handlers::Action,
    ) {
        use crate::handlers::EventKind;
        use crate::sense::Sense;
        let sense = match kind {
            EventKind::Click => Sense::CLICK,
            EventKind::DragStarted
            | EventKind::DragMoved
            | EventKind::DragDropped
            | EventKind::DragCancelled => Sense::DRAG,
            EventKind::Shortcut => Sense::NONE,
        };
        if let Some(element) = self.node_mut(id).element.as_mut() {
            element.interaction.sense |= sense;
        }
        self.handlers_mut(id).on(kind, move |event| action(event));
    }

    /// Make `id` the single root of this tree.
    pub(crate) fn set_root(&mut self, id: ElementId) {
        self.roots.clear();
        self.roots.push(id);
    }

    pub(crate) fn template_of(&self, id: ElementId) -> TemplateId {
        self.node(id).template
    }

    pub(crate) fn key_of(&self, id: ElementId) -> Option<Id> {
        self.node(id).key
    }

    pub(crate) fn is_reused(&self, id: ElementId) -> bool {
        self.node(id).reused
    }

    pub(crate) fn path_of(&self, id: ElementId) -> Option<Id> {
        self.node(id).path
    }

    fn node(&self, id: ElementId) -> &TreeNode {
        &self.nodes[id.index()]
    }

    fn node_mut(&mut self, id: ElementId) -> &mut TreeNode {
        &mut self.nodes[id.index()]
    }

    /// The declared element, for a helper building on this node.
    pub fn element_mut(&mut self, id: ElementId) -> Option<&mut Element> {
        self.node_mut(id).element.as_mut()
    }

    /// The handlers this node's declaration installed.
    pub(crate) fn handlers_mut(&mut self, id: ElementId) -> &mut Handlers {
        &mut self.node_mut(id).handlers
    }

    /// Stamp a declaration root with the component's identity.
    ///
    /// The wrapper does this after `declare`, so a component can create its
    /// root with a plain helper and still get the right identity.
    pub(crate) fn stamp_root(&mut self, id: ElementId, template: TemplateId, key: Option<Id>) {
        let node = self.node_mut(id);
        node.template = template;
        node.key = key;
    }

    /// Take a declaration's element, handlers, children and component bookkeeping; the
    /// slot is consumed once.
    pub(crate) fn take_declare(&mut self, id: ElementId) -> Declare {
        let node = self.node_mut(id);
        let mut element = node
            .element
            .take()
            .expect("a declaration is consumed once per reconcile");
        // The builders mutate `layout` and `paint` directly; this is where the declaration
        // becomes the sheet's base, so capture it after every mutation. Interaction has
        // its own base because a sheet may write the cursor and pointer behavior.
        element.inline_layout = element.layout.clone();
        element.inline_paint = element.paint.clone();
        element.inline_interaction = element.interaction.clone();
        Declare {
            template: node.template,
            key: node.key,
            element,
            handlers: std::mem::take(&mut node.handlers),
            style: node.style.take(),
            decl: node.decl.take(),
            stylesheet: node.stylesheet.take(),
            children: node.children.clone(),
            path: node.path,
            props: node.props,
            instance: node.instance.take(),
            deps: std::mem::take(&mut node.deps),
            own_deps: std::mem::take(&mut node.own_deps),
            env: node.env.take(),
            build_env: node.build_env.take(),
        }
    }
}

/// One declaration, taken out of the frame tree for the reconcile pass.
pub(crate) struct Declare {
    pub template: TemplateId,
    pub key: Option<Id>,
    pub element: Element,
    pub handlers: Handlers,
    pub style: Option<crate::view::StyleFacts>,
    pub decl: Option<crate::view::Decl>,
    pub stylesheet: Option<crate::view::StyleEnv>,
    pub children: SmallVec<[ElementId; 4]>,
    pub path: Option<Id>,
    pub props: Option<u64>,
    pub instance: Option<NodeInstance>,
    pub deps: Vec<Dep>,
    pub own_deps: Vec<Dep>,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
    pub(crate) build_env: Option<std::sync::Arc<crate::env::Env>>,
}

impl Default for ElementTree {
    fn default() -> Self {
        Self::new()
    }
}

/// A stable fingerprint of props, for [`Template::props_fingerprint`].
pub fn props_hash(props: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    props.hash(&mut hasher);
    hasher.finish()
}

/// A component: code that declares one element and its children.
///
/// A template is rebuilt when the engine decides its inputs changed; the caller
/// never names a retention mode. State that must survive the rebuild lives in a
/// signal, not in the component.
pub trait Template: 'static + Sized {
    /// The key among siblings; `None` uses position.
    fn key(&self) -> Option<Id> {
        None
    }

    fn template_id(&self) -> TemplateId {
        TemplateId::of::<Self>()
    }

    /// A fingerprint of the props this component was given, when it may be reused.
    ///
    /// The engine keeps a component's retained subtree when this fingerprint and every
    /// fact the subtree read are unchanged. `None` (the default) never reuses it: the
    /// declaration is forwarded without a comparable copy of its props.
    fn props_fingerprint(&self) -> Option<u64> {
        None
    }

    /// Whether the retained props compare equal to this declaration's value.
    ///
    /// Templates whose props are not retained answer `false`; only a component can
    /// compare its concrete value against the one the retained tree kept.
    fn same_props(&self, _retained: &NodeInstance) -> bool {
        false
    }

    /// The value to keep on the retained node, when this template has one.
    fn retained_instance(&self) -> Option<NodeInstance> {
        None
    }

    /// Write this component's root and children into `tree`.
    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId;

    /// Write this component into `tree` and return its node id.
    fn build(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        self.build_at(cx, tree, 0)
    }

    /// Build this component as the child at `position` among its siblings.
    ///
    /// The position is part of the declaration path, so an unkeyed child keeps
    /// its signal cells only while it stays in the same place; a key overrides
    /// position and keeps them across a reorder.
    fn build_at(self, cx: &mut Cx<'_>, tree: &mut ElementTree, position: u32) -> ElementId {
        let template = self.template_id();
        let key = self.key();
        let props = self.props_fingerprint();
        let path = node_path(cx.scope(), key, position, template);
        let retained = cx.reuse_instance(path);
        let same_props = || {
            retained
                .as_ref()
                .is_none_or(|previous| self.same_props(previous))
        };
        if cx.reuse(path, props, same_props) {
            return tree.declare_reused(template, key, path);
        }
        drop(retained);
        let instance = self.retained_instance();
        let rebuildable = instance.as_ref().is_some_and(NodeInstance::can_rebuild);
        // A scope that can answer a write itself owns its signal reads. Every other
        // scope lets the write reach the enclosing component, so the full pass can
        // get there.
        let owns_reads = rebuildable;
        let root = cx.with_scope(path, |cx| {
            cx.begin_component();
            let root = self.declare(cx, tree);
            let reads = cx.end_component(owns_reads);
            tree.set_component(root, path, props, reads.all, reads.own);
            tree.node_mut(root).build_env = cx.env.clone();
            tree.set_env_if_absent(root, cx.env.clone());
            root
        });
        if let Some(value) = instance {
            tree.set_instance(root, value);
        }
        tree.stamp_root(root, template, key);
        root
    }
}

/// The object-safe face of a template, as child lists and hosts see it.
pub trait DynTemplate: 'static {
    /// Write this template into `tree`, consuming the boxed value.
    fn build(self: Box<Self>, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId;

    /// Write this template as the child at `position` among its siblings.
    fn build_at(
        self: Box<Self>,
        cx: &mut Cx<'_>,
        tree: &mut ElementTree,
        position: u32,
    ) -> ElementId;

    /// The component type behind the box; a host stamps it onto the root.
    fn template_id(&self) -> TemplateId;

    /// The key among siblings, as the concrete template answers it.
    fn key(&self) -> Option<Id>;

    /// The props fingerprint, as the concrete template answers it.
    fn props_fingerprint(&self) -> Option<u64>;

    /// Compare the retained props with this value, when the template has a value.
    fn same_props(&self, retained: &NodeInstance) -> bool;

    /// The retained value this declaration contributes, when it has one.
    fn retained_instance(&self) -> Option<NodeInstance> {
        None
    }

    /// Declare the root this template stands for, without the path and component
    /// bookkeeping a positioned child gets.
    ///
    /// A transparent wrapper contributes the identity of what it wraps, so it
    /// declares through here: one retained node keeps one declaration scope, and
    /// the reads made inside it are attributed to the path the node will carry.
    fn declare(self: Box<Self>, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId;
}

impl<T: Template> DynTemplate for T {
    fn build(self: Box<Self>, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        <T as Template>::build(*self, cx, tree)
    }

    fn build_at(
        self: Box<Self>,
        cx: &mut Cx<'_>,
        tree: &mut ElementTree,
        position: u32,
    ) -> ElementId {
        <T as Template>::build_at(*self, cx, tree, position)
    }

    fn declare(self: Box<Self>, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        <T as Template>::declare(*self, cx, tree)
    }

    fn template_id(&self) -> TemplateId {
        <T as Template>::template_id(self)
    }

    fn key(&self) -> Option<Id> {
        <T as Template>::key(self)
    }

    fn props_fingerprint(&self) -> Option<u64> {
        <T as Template>::props_fingerprint(self)
    }

    fn same_props(&self, retained: &NodeInstance) -> bool {
        <T as Template>::same_props(self, retained)
    }

    fn retained_instance(&self) -> Option<NodeInstance> {
        <T as Template>::retained_instance(self)
    }
}

/// A boxed template is a template, so a host can build an app's view without naming
/// the component type it holds.
impl Template for Box<dyn DynTemplate> {
    fn template_id(&self) -> TemplateId {
        (**self).template_id()
    }

    fn key(&self) -> Option<Id> {
        (**self).key()
    }

    fn props_fingerprint(&self) -> Option<u64> {
        (**self).props_fingerprint()
    }

    fn same_props(&self, retained: &NodeInstance) -> bool {
        (**self).same_props(retained)
    }

    fn retained_instance(&self) -> Option<NodeInstance> {
        (**self).retained_instance()
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        DynTemplate::declare(self, cx, tree)
    }

    fn build_at(self, cx: &mut Cx<'_>, tree: &mut ElementTree, position: u32) -> ElementId {
        DynTemplate::build_at(self, cx, tree, position)
    }
}

/// A heterogeneous child list.
///
/// A component that composes children stores them without naming their types,
/// so `div().child(editor(...)).child(label(...))` has one shape. The boxes are
/// frame-scoped; the reconciler consumes them into the declaration tree.
pub(crate) struct Children {
    items: Vec<Box<dyn DynTemplate>>,
}

impl Children {
    pub(crate) fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub(crate) fn push<T: Template>(&mut self, child: T) {
        self.items.push(Box::new(child));
    }

    /// Build every child in declaration order, numbering them by position.
    pub(crate) fn build(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> SmallVec<[ElementId; 4]> {
        self.items
            .into_iter()
            .enumerate()
            .map(|(position, child)| child.build_at(cx, tree, position as u32))
            .collect()
    }
}

impl Default for Children {
    fn default() -> Self {
        Self::new()
    }
}

/// The lifecycle hooks a retained component value can answer.
///
/// `ui-core` carries the trait object; the component layer implements it.
pub trait NodeHooks {
    fn on_mount(&self, cx: &mut Cx<'_>);
    fn on_unmount(&self, cx: &mut Cx<'_>);
}

/// A retained value that can produce its own declaration again.
///
/// A signal write queues the scopes that read it, and the reconciler rebuilds
/// exactly those subtrees. The closure or component value that declared the
/// node is the only thing that can answer its view again.
pub(crate) trait NodeRebuild {
    fn rebuild(&self) -> Box<dyn DynTemplate>;
}

#[derive(Clone)]
pub struct NodeInstance {
    value: std::sync::Arc<dyn std::any::Any>,
    kind: TemplateId,
    hooks: Option<std::sync::Arc<dyn NodeHooks>>,
    rebuild: Option<std::sync::Arc<dyn NodeRebuild>>,
}

impl NodeInstance {
    pub(crate) fn with_hooks<T: NodeHooks + NodeRebuild + 'static>(value: T) -> Self {
        let value = std::sync::Arc::new(value);
        Self {
            kind: TemplateId::of::<T>(),
            hooks: Some(value.clone()),
            rebuild: Some(value.clone()),
            value,
        }
    }

    pub(crate) fn rebuild(&self) -> Option<Box<dyn DynTemplate>> {
        self.rebuild.as_ref().map(|value| value.rebuild())
    }

    pub(crate) fn rebuilder(&self) -> Option<std::sync::Arc<dyn NodeRebuild>> {
        self.rebuild.clone()
    }

    pub(crate) fn can_rebuild(&self) -> bool {
        self.rebuild.is_some()
    }

    pub(crate) fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        if self.kind != TemplateId::of::<T>() {
            return None;
        }
        self.value.downcast_ref::<T>()
    }

    pub(crate) fn hooks(&self) -> Option<&dyn NodeHooks> {
        self.hooks.as_deref()
    }
}

/// One retained element.
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    /// Stable routing identity, derived from the parent's route and this node's
    /// key (or position) and template type.
    pub route: Id,
    pub key: Option<Id>,
    pub template: TemplateId,
    pub element: Element,
    pub children: SmallVec<[NodeId; 8]>,
    /// Selector metadata resolved from the latest declaration.
    pub style: Option<crate::view::StyleFacts>,
    /// Inline declarations from the view builder.
    pub decl: Option<crate::view::Decl>,
    /// The style the last pass resolved, which this node's children read as their parent.
    pub(crate) style_record: Option<crate::style::StyleRecord>,
    /// Why this node must style again next pass; cleared by the pass.
    pub(crate) restyle: crate::style::Restyle,
    /// Subtree stylesheet installed by the view builder.
    pub stylesheet: Option<crate::view::StyleEnv>,
    /// The handlers the latest declaration installed; refreshed every pass.
    pub handlers: Handlers,
    /// The declaration path of the component, when this node was built by one.
    pub(crate) path: Option<Id>,
    pub(crate) props: Option<u64>,
    /// The retained component value, when this node was built by a component.
    pub instance: Option<NodeInstance>,
    /// Everything the component and its descendants read when it was declared.
    pub(crate) deps: Vec<Dep>,
    /// What the component's own declaration read, as opposed to its subtree.
    pub(crate) own_deps: Vec<Dep>,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
    pub(crate) build_env: Option<std::sync::Arc<crate::env::Env>>,
    /// Kept for an exit leg, detached from the live parent.
    pub held: bool,
}

impl Node {
    /// The rect as drawn and hit tested, every paint-time displacement folded in.
    pub fn visual_rect(&self) -> crate::geom::Rect {
        self.element.state.visual_rect()
    }

    /// The clip in force at this node, intersected through its ancestors.
    pub fn clip_mask(&self) -> crate::geom::Rect {
        self.element.state.clip.mask
    }

    /// The cursor this node's own declaration asks for, if any.
    pub fn cursor(&self) -> Option<crate::cursor::CursorShape> {
        self.element.interaction.cursor
    }

    /// How this node takes the pointer, with inherited inertness folded in.
    pub fn hit_behavior(&self) -> crate::hit::HitBehavior {
        crate::hit::content_hit_behavior(
            self.element.content.as_deref(),
            self.element.interaction.sense,
            self.element.interaction.disabled || self.element.state.inherited.disabled,
        )
    }
}

struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// The fields a fresh retained node starts with.
pub(crate) struct NodeInit {
    pub parent: Option<NodeId>,
    pub route: Id,
    pub key: Option<Id>,
    pub template: TemplateId,
    pub element: Element,
    pub handlers: Handlers,
    pub style: Option<crate::view::StyleFacts>,
    pub decl: Option<crate::view::Decl>,
    pub stylesheet: Option<crate::view::StyleEnv>,
    pub path: Option<Id>,
    pub props: Option<u64>,
    pub instance: Option<NodeInstance>,
    pub deps: Vec<Dep>,
    pub own_deps: Vec<Dep>,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
    pub(crate) build_env: Option<std::sync::Arc<crate::env::Env>>,
}

/// The retained element arena.
///
/// Slots are reused with a bumped generation, so a stale `NodeId` reads as
/// absent instead of pointing at an unrelated node.
pub(crate) struct ElementArena {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

impl ElementArena {
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
        }
    }

    pub(crate) fn insert(&mut self, init: NodeInit) -> NodeId {
        let NodeInit {
            parent,
            route,
            key,
            template,
            element,
            handlers,
            style,
            decl,
            stylesheet,
            path,
            props,
            instance,
            deps,
            own_deps,
            env,
            build_env,
        } = init;
        let (index, generation) = match self.free.pop() {
            Some(index) => (index, self.slots[index as usize].generation),
            None => {
                let index = self.slots.len() as u32;
                self.slots.push(Slot {
                    generation: 0,
                    node: None,
                });
                (index, 0)
            }
        };
        let id = NodeId::from_raw(index, generation);
        self.slots[index as usize].node = Some(Node {
            id,
            parent,
            route,
            key,
            template,
            element,
            children: SmallVec::new(),
            handlers,
            style,
            decl,
            style_record: None,
            restyle: crate::style::Restyle::None,
            stylesheet,
            path,
            props,
            deps,
            own_deps,
            env,
            build_env,
            instance,
            held: false,
        });
        id
    }

    pub(crate) fn get(&self, id: NodeId) -> Option<&Node> {
        self.slots
            .get(id.index())?
            .node
            .as_ref()
            .filter(|node| node.id == id)
    }

    pub(crate) fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.slots
            .get_mut(id.index())?
            .node
            .as_mut()
            .filter(|node| node.id == id)
    }

    pub(crate) fn remove(&mut self, id: NodeId) -> Option<Node> {
        let slot = self.slots.get_mut(id.index())?;
        let is_current = slot.node.as_ref().is_some_and(|node| node.id == id);
        if !is_current {
            return None;
        }
        let node = slot.node.take()?;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(id.index() as u32);
        Some(node)
    }

    /// Remove `id` and every descendant; returns the number removed.
    pub(crate) fn remove_subtree(&mut self, id: NodeId) -> usize {
        let children = self
            .get(id)
            .map(|node| node.children.clone())
            .unwrap_or_default();
        let mut removed = 0;
        for child in children {
            removed += self.remove_subtree(child);
        }
        if self.remove(id).is_some() {
            removed += 1;
        }
        removed
    }

    pub(crate) fn set_children(&mut self, id: NodeId, children: SmallVec<[NodeId; 8]>) {
        if let Some(node) = self.get_mut(id) {
            node.children = children;
        }
    }

    /// Slots that currently hold a node, held nodes included.
    pub(crate) fn len(&self) -> usize {
        self.slots.iter().filter(|slot| slot.node.is_some()).count()
    }

    /// Every live node, in slot order; held nodes included.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Node> {
        self.slots.iter().filter_map(|slot| slot.node.as_ref())
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Node> {
        self.slots.iter_mut().filter_map(|slot| slot.node.as_mut())
    }
}

impl Default for ElementArena {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Hash)]
struct PathSalt {
    key: Option<Id>,
    position: u32,
    template: TemplateId,
}

/// The declaration path of one node: its parent's path plus its own identity.
///
/// Keys outrank position, so a keyed child keeps its path across a reorder;
/// position and template type tell unkeyed siblings apart.
pub(crate) fn node_path(parent: Id, key: Option<Id>, position: u32, template: TemplateId) -> Id {
    let position = if key.is_some() { 0 } else { position };
    parent.with(PathSalt {
        key,
        position,
        template,
    })
}
