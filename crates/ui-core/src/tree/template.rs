//! Frame declarations and the retained element arena.
//!
//! Views declare elements and their children; the engine owns the retained nodes.

use std::any::TypeId;

use smallvec::SmallVec;

use crate::cx::Cx;
use crate::foundation::id::{Id, NodeId};
use crate::input::handlers::Handlers;
use crate::reactive::memo::Dep;
use crate::tree::element::ElementData;

/// The declaration path a root template is built under.
pub(crate) const ROOT_SCOPE: Id = Id::str("ui-root");

/// A Rust type tag used in build paths and element identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TemplateId(TypeId);

impl TemplateId {
    pub fn of<T: 'static + ?Sized>() -> Self {
        Self(TypeId::of::<T>())
    }
}

pub(crate) use crate::tree::inspect::ScopeKind;

#[derive(Clone)]
pub(crate) struct ScopeRecord<Output> {
    pub path: Id,
    pub parent: Id,
    pub identity_parent: Id,
    pub position: u32,
    pub kind: ScopeKind,
    pub focus: Option<crate::view::FocusScopePolicy>,
    pub popup: Option<crate::view::PopupDeclaration>,
    pub lazy: Option<crate::view::LazyBoundary>,
    pub props: Option<u64>,
    pub instance: Option<NodeInstance>,
    pub deps: Vec<Dep>,
    pub own_deps: Vec<Dep>,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
    pub provided: Option<std::rc::Rc<crate::view::ProvidedEnvironment>>,
    pub component_inputs: crate::view::ComponentInputs,
    pub output: Output,
    pub overlay: crate::view::ViewOverlay,
    pub permits_inner_rebuild: bool,
}

pub(crate) type ScopeDeclaration = ScopeRecord<crate::tree::output::FrameRegionId>;
pub(crate) type BuildScope = ScopeRecord<crate::tree::output::RegionId>;

/// One element's slot in a frame declaration tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ElementId(u32);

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
    reference: Option<crate::tree::reference::ElementRef>,
    inputs: crate::style::StyleInputs,
    template: TemplateId,
    key: Option<Id>,
    /// Taken by the one reconcile pass; a second take is a component bug.
    element: Option<ElementData>,
    children: SmallVec<[ElementId; 4]>,
    /// Installed fresh every declare and never compared; see [`Handlers`].
    handlers: Handlers,
    owner: Id,
    placement: Id,
    /// The inherited context captured where this node was declared.
    env: Option<std::sync::Arc<crate::env::Env>>,
    /// Selectors this node exposes to the style resolve pass.
    style: Option<crate::view::StyleFacts>,
    /// Inline declarations from the view builder.
    decl: Option<crate::view::Decl>,
    /// The build kept the retained subtree and has no declaration for this node.
    reused: Option<NodeId>,
}

/// The frame-scoped declaration tree.
///
/// Nodes are stored in an index arena, so a child list costs a `SmallVec` of
/// ids rather than a boxed tree. The tree is consumed by one reconcile pass and
/// dropped with the frame.
pub(crate) struct ElementTree {
    pub(crate) invalid_output: bool,
    pub(crate) regions: crate::tree::output::FrameRegions,
    pub(crate) receivers: crate::foundation::collections::FastMap<
        ElementId,
        crate::tree::output::Receiver<ElementId, crate::tree::output::FrameRegionId>,
    >,
    nodes: Vec<TreeNode>,
    roots: SmallVec<[ElementId; 4]>,
    pub(crate) scopes: Vec<ScopeDeclaration>,
    pub(crate) reused_scopes: Vec<Id>,
    pub(crate) reused_instances: Vec<(Id, NodeInstance)>,
    outputs: crate::foundation::collections::FastMap<ElementId, NodeId>,
}

impl ElementTree {
    pub(crate) fn new() -> Self {
        Self {
            invalid_output: false,
            regions: Default::default(),
            receivers: Default::default(),
            nodes: Vec::new(),
            roots: SmallVec::new(),
            scopes: Vec::new(),
            reused_scopes: Vec::new(),
            reused_instances: Vec::new(),
            outputs: crate::foundation::collections::FastMap::default(),
        }
    }

    /// Empty the tree for the next build, keeping its allocation.
    pub(crate) fn reset(&mut self) {
        self.invalid_output = false;
        self.regions.clear();
        self.receivers.clear();
        self.nodes.clear();
        self.roots.clear();
        self.scopes.clear();
        self.reused_scopes.clear();
        self.reused_instances.clear();
        self.outputs.clear();
    }

    /// Add a declaration node and return its id.
    pub(crate) fn declare(
        &mut self,
        template: TemplateId,
        key: Option<Id>,
        element: ElementData,
    ) -> ElementId {
        let id = ElementId::new(self.nodes.len());
        self.nodes.push(TreeNode {
            reference: None,
            inputs: crate::style::StyleInputs::default(),
            template,
            key,
            element: Some(element),
            children: SmallVec::new(),
            handlers: Handlers::default(),
            owner: ROOT_SCOPE,
            placement: ROOT_SCOPE,
            env: None,
            style: None,
            decl: None,
            reused: None,
        });
        id
    }

    /// Record that the build kept this component's retained subtree.
    pub(crate) fn declare_reused(
        &mut self,
        path: Id,
        facts: crate::cx::Reuse,
    ) -> crate::tree::output::FrameRegionId {
        let elements: Vec<_> = facts
            .elements
            .into_iter()
            .map(|element| self.reused_element(element))
            .collect();
        let root = elements
            .iter()
            .copied()
            .find(|element| self.output(*element) == facts.output);
        self.reused_scopes.push(path);
        let region = self.regions.reused(path, elements, root, facts.region);
        if let Some(entry) = self
            .regions
            .entries
            .get_mut(crate::tree::output::FrameRegions::index(region))
        {
            entry.items.extend(
                facts
                    .spans
                    .into_iter()
                    .map(crate::tree::output::OutputItem::Inline),
            );
        }
        region
    }

    fn reused_element(&mut self, facts: crate::cx::ReusedElement) -> ElementId {
        let id = ElementId::new(self.nodes.len());
        self.nodes.push(TreeNode {
            reference: None,
            inputs: crate::style::StyleInputs::default(),
            template: facts.template,
            key: facts.key,
            element: None,
            children: SmallVec::new(),
            handlers: Handlers::default(),
            owner: facts.owner,
            placement: facts.placement,
            env: None,
            style: None,
            decl: None,
            reused: Some(facts.output),
        });
        self.outputs.insert(id, facts.output);
        id
    }

    #[cfg(test)]
    pub(crate) fn child_region(
        &mut self,
        parent: ElementId,
        region: crate::tree::output::FrameRegionId,
    ) {
        let elements = self.regions.elements(region);
        self.receivers
            .entry(parent)
            .or_insert_with(|| crate::tree::output::Receiver {
                items: Vec::new(),
                paragraph: None,
                projections: Vec::new(),
            })
            .items
            .push(crate::tree::output::OutputItem::Region(region));
        self.children(parent, elements);
    }

    pub(crate) fn set_owner(&mut self, id: ElementId, owner: Id) {
        self.node_mut(id).owner = owner;
    }

    pub(crate) fn set_reference(
        &mut self,
        id: ElementId,
        reference: Option<crate::tree::reference::ElementRef>,
    ) {
        self.node_mut(id).reference = reference;
    }

    pub(crate) fn stamp_placement(&mut self, id: ElementId, path: Id) {
        self.node_mut(id).placement = path;
    }

    pub(crate) fn bind_output(&mut self, id: ElementId, output: NodeId) {
        self.outputs.insert(id, output);
    }

    pub(crate) fn output(&self, id: ElementId) -> Option<NodeId> {
        self.outputs.get(&id).copied()
    }

    /// Start an element declaration; its builder stamps the element's own identity.
    pub(crate) fn declare_root(&mut self, element: ElementData) -> ElementId {
        self.declare(TemplateId::of::<()>(), None, element)
    }

    /// Attach `child` to a declaration parent.
    pub(crate) fn child(&mut self, parent: ElementId, child: ElementId) {
        self.node_mut(parent).children.push(child);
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

    pub(crate) fn overlay_attributes(
        &mut self,
        id: ElementId,
        attributes: &crate::tree::attributes::RootAttributes,
    ) {
        let values = attributes.values();
        {
            let node = self.node_mut(id);
            let style = &attributes.node.facts;
            let lower = node.style.get_or_insert_with(Default::default);
            if style.role.is_some() {
                lower.role = style.role;
            }
            if style.node_id.is_some() {
                lower.node_id = style.node_id;
            }
            for class in &style.classes {
                lower.set_class(*class, true);
            }
            lower.states = attributes
                .node
                .states
                .overlay_states(lower.states, style.states);
            if lower.is_empty() {
                node.style = None;
            }
            if values != Default::default() {
                node.decl
                    .get_or_insert_with(Default::default)
                    .overlay(&values);
            }
        }
        if let Some(element) = self.node_mut(id).element.as_mut() {
            values.apply(element);
            element.inline_layout = element.layout.clone();
            element.inline_paint = element.paint.clone();
            element.inline_interaction = element.interaction.clone();
            element.inline_text = element.text.clone();
            element
                .paint
                .shapes
                .extend(attributes.style.values.shapes.clone());
            element.inline_paint.shapes = element.paint.shapes.clone();
            if let Some(classes) = &attributes.style.transition_classes {
                element.transition_classes = classes.clone();
            }
        }
        if let Some(reference) = &attributes.node.reference {
            self.set_reference(id, Some(reference.clone()));
        }
        self.overlay_style_inputs(id, attributes.inputs());
        for (kinds, action) in &attributes.interaction.handlers {
            self.on_action(id, *kinds, action.clone());
        }
    }

    /// The view declaration carried by this node.
    #[cfg(test)]
    pub(crate) fn style(&self, id: ElementId) -> Option<&crate::view::StyleFacts> {
        self.node(id).style.as_ref()
    }

    /// Set or clear the selector role without changing other facts.
    #[cfg(test)]
    pub(crate) fn set_role(&mut self, id: ElementId, role: Option<crate::view::Role>) {
        self.update_style_facts(id, |facts| facts.role = role);
    }

    /// Add or remove a class; repeated additions leave one membership.
    #[cfg(test)]
    pub(crate) fn set_class(&mut self, id: ElementId, class: crate::view::Class, enabled: bool) {
        self.update_style_facts(id, |facts| facts.set_class(class, enabled));
    }

    /// Update only the specified control-owned bits on this declaration.
    #[cfg(test)]
    pub(crate) fn set_state(
        &mut self,
        id: ElementId,
        state: crate::view::ControlState,
        enabled: bool,
    ) {
        self.node_mut(id).inputs.clear_state_signals(state);
        self.update_style_facts(id, |facts| facts.set_state(state, enabled));
    }

    #[cfg(test)]
    fn update_style_facts(
        &mut self,
        id: ElementId,
        update: impl FnOnce(&mut crate::view::StyleFacts),
    ) {
        let node = self.node_mut(id);
        let facts = node.style.get_or_insert_with(Default::default);
        update(facts);
        if facts.is_empty() {
            node.style = None;
        }
    }

    pub(crate) fn overlay_style_inputs(
        &mut self,
        id: ElementId,
        inputs: crate::style::StyleInputs,
    ) {
        self.node_mut(id).inputs.overlay(inputs);
    }

    pub(crate) fn add_style_sources(&mut self, id: ElementId, sources: &[Id]) {
        self.node_mut(id).inputs.add_sources(sources);
    }

    /// Attach several children in order.
    pub(crate) fn children(
        &mut self,
        parent: ElementId,
        children: impl IntoIterator<Item = ElementId>,
    ) {
        for child in children {
            self.child(parent, child);
        }
    }

    /// Install one handler for a single event kind or a `|` combination.
    ///
    /// A node with a handler but no sense never hears its gesture: hit testing skips it.
    /// The dedicated methods set the same bits, so both paths route alike.
    #[cfg(test)]
    pub(crate) fn on(
        &mut self,
        id: ElementId,
        kinds: impl Into<crate::input::handlers::EventKinds>,
        action: impl Fn(&mut crate::input::handlers::EventCtx<'_>) + 'static,
    ) {
        self.on_action(id, kinds.into(), std::rc::Rc::new(action));
    }

    pub(crate) fn on_action(
        &mut self,
        id: ElementId,
        kinds: crate::input::handlers::EventKinds,
        action: crate::input::handlers::Action,
    ) {
        if let Some(element) = self.node_mut(id).element.as_mut() {
            element.interaction.sense |= kinds.sense();
        }
        self.handlers_mut(id).push(kinds, action);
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
        self.node(id).reused.is_some()
    }

    pub(crate) fn reused_output(&self, id: ElementId) -> Option<NodeId> {
        self.node(id).reused
    }

    pub(crate) fn owner_of(&self, id: ElementId) -> Id {
        self.node(id).owner
    }

    pub(crate) fn placement_of(&self, id: ElementId) -> Id {
        self.node(id).placement
    }

    fn node(&self, id: ElementId) -> &TreeNode {
        &self.nodes[id.index()]
    }

    fn node_mut(&mut self, id: ElementId) -> &mut TreeNode {
        &mut self.nodes[id.index()]
    }

    /// The declared element, for a helper building on this node.
    #[cfg(test)]
    pub(crate) fn element_mut(&mut self, id: ElementId) -> Option<&mut ElementData> {
        self.node_mut(id).element.as_mut()
    }

    /// The handlers this node's declaration installed.
    pub(crate) fn handlers_mut(&mut self, id: ElementId) -> &mut Handlers {
        &mut self.node_mut(id).handlers
    }

    /// Stamp an element's own identity, without replacing its composition placement.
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
        element.inline_text = element.text.clone();
        Declare {
            reference: node.reference.take(),
            inputs: std::mem::take(&mut node.inputs),
            template: node.template,
            key: node.key,
            element,
            handlers: std::mem::take(&mut node.handlers),
            style: node.style.take(),
            decl: node.decl.take(),
            children: node.children.clone(),
            owner: node.owner,
            placement: node.placement,
            env: node.env.take(),
        }
    }
}

/// One declaration, taken out of the frame tree for the reconcile pass.
pub(crate) struct Declare {
    pub reference: Option<crate::tree::reference::ElementRef>,
    pub inputs: crate::style::StyleInputs,
    pub template: TemplateId,
    pub key: Option<Id>,
    pub element: ElementData,
    pub handlers: Handlers,
    pub style: Option<crate::view::StyleFacts>,
    pub decl: Option<crate::view::Decl>,
    pub children: SmallVec<[ElementId; 4]>,
    pub owner: Id,
    pub placement: Id,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
}

impl Default for ElementTree {
    fn default() -> Self {
        Self::new()
    }
}

/// A stable fingerprint of component props.
pub(crate) fn props_hash(props: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    props.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone)]
pub(crate) struct ProjectionRecord<Output> {
    pub source: crate::view::ProjectionSource,
    pub placement: Id,
    pub owner: Id,
    pub parent: Output,
    pub outputs: Vec<Output>,
    pub spans: std::ops::Range<usize>,
}

/// The lifecycle hooks a retained component value can answer.
///
/// `ui-core` carries the trait object; the component layer implements it.
pub(crate) trait NodeHooks {
    fn on_mount(&self, cx: &mut Cx<'_>);
    fn on_unmount(&self, cx: &mut Cx<'_>);
}

/// A retained value that can produce its own declaration again.
///
/// A signal write queues the scopes that read it, and the reconciler rebuilds
/// exactly those subtrees. The closure or component value that declared the
/// node is the only thing that can answer its view again.
pub(crate) trait NodeRebuild {
    fn rebuild(&self) -> crate::view::View;
}

#[derive(Clone)]
pub(crate) struct NodeInstance {
    value: std::sync::Arc<dyn std::any::Any>,
    kind: TemplateId,
    hooks: Option<std::sync::Arc<dyn NodeHooks>>,
    rebuild: Option<std::sync::Arc<dyn NodeRebuild>>,
    component_name: Option<&'static str>,
}

impl NodeInstance {
    pub(crate) fn with_component_name(mut self, name: Option<&'static str>) -> Self {
        self.component_name = name;
        self
    }

    pub(crate) fn component_name(&self) -> Option<&'static str> {
        self.component_name
    }

    pub(crate) fn without_rebuild(mut self) -> Self {
        self.rebuild = None;
        self
    }

    pub(crate) fn with_hooks<T: NodeHooks + NodeRebuild + 'static>(value: T) -> Self {
        let value = std::sync::Arc::new(value);
        Self {
            kind: TemplateId::of::<T>(),
            hooks: Some(value.clone()),
            rebuild: Some(value.clone()),
            value,
            component_name: None,
        }
    }

    pub(crate) fn rebuild(&self) -> Option<crate::view::View> {
        self.rebuild.as_ref().map(|value| value.rebuild())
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
    pub(crate) reference: Option<crate::tree::reference::MountedRef>,
    pub(crate) formatting: crate::style::FormattingContext,
    pub inputs: crate::style::StyleInputs,
    pub id: NodeId,
    pub parent: Option<NodeId>,
    /// Stable routing identity, derived from the parent's route and this node's
    /// key (or position) and template type.
    pub route: Id,
    pub key: Option<Id>,
    pub template: TemplateId,
    pub element: ElementData,
    pub children: SmallVec<[NodeId; 8]>,
    /// Selector metadata resolved from the latest declaration.
    pub style: Option<crate::view::StyleFacts>,
    /// Inline declarations from the view builder.
    pub(crate) decl: Option<crate::view::Decl>,
    /// The style the last pass resolved, which this node's children read as their parent.
    pub(crate) style_record: Option<crate::style::StyleRecord>,
    /// Why this node must style again next pass; cleared by the pass.
    pub(crate) restyle: crate::style::Restyle,
    /// The handlers the latest declaration installed; refreshed every pass.
    pub handlers: Handlers,
    pub(crate) owner: Id,
    pub(crate) placement: Id,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
    /// Kept for an exit leg, detached from the live parent.
    pub held: bool,
    pub(crate) frozen_style_parent: Option<Box<crate::style::DisplayStyle>>,
    /// Kept only as an ancestor/compositing shell for a leaving descendant.
    ///
    /// The shell keeps its transform, clip and group context, but paints none of its own
    /// shapes or content. That lets a descendant finish its leave leg without freezing the
    /// removed ancestor's own pixels above it.
    pub(crate) paint_shell: bool,
}

impl Node {
    /// The rect as drawn and hit tested, every paint-time displacement folded in.
    pub fn visual_rect(&self) -> crate::foundation::geom::Rect {
        self.element.state.visual_rect()
    }

    /// The clip in force at this node, intersected through its ancestors.
    pub fn clip_mask(&self) -> crate::foundation::geom::Rect {
        self.element.state.clip.mask
    }

    pub fn editor_geometry(&self) -> Option<crate::text::TextGeometry> {
        self.element
            .content
            .as_ref()?
            .editor_geometry(self.visual_rect(), self.element.state.layout.used_inset)
    }

    /// The cursor this node's own declaration asks for, if any.
    pub fn cursor(&self) -> Option<crate::foundation::cursor::CursorShape> {
        self.element.interaction.cursor
    }

    pub fn scroll_behavior(&self) -> crate::input::scroll::ScrollBehavior {
        self.element.interaction.scroll_behavior
    }

    pub fn overscroll_behavior(
        &self,
    ) -> (
        crate::input::scroll::OverscrollBehavior,
        crate::input::scroll::OverscrollBehavior,
    ) {
        (
            self.element.interaction.overscroll_x,
            self.element.interaction.overscroll_y,
        )
    }

    /// The interactions this node subscribes to.
    pub fn sense(&self) -> crate::input::sense::Sense {
        self.element.interaction.sense
    }

    /// Neutral control facts, separate from selector roles.
    pub fn semantics(&self) -> &crate::input::event::Semantics {
        &self.element.interaction.semantics
    }

    /// Whether this node or an ancestor made its subtree inert.
    pub fn is_disabled(&self) -> bool {
        self.element.interaction.disabled
            || self.element.interaction.unavailable
            || self.element.state.inherited.disabled
    }

    /// How this node takes the pointer, with inherited inertness folded in.
    pub fn hit_behavior(&self) -> crate::input::hit::HitBehavior {
        if self.element.paint.hidden {
            return crate::input::hit::HitBehavior::Ignore;
        }
        crate::input::hit::content_hit_behavior(
            self.element.content.as_deref(),
            self.element.interaction.sense,
            self.is_disabled(),
        )
    }
}

struct Slot {
    generation: u32,
    node: Option<Node>,
}

/// The fields a fresh retained node starts with.
pub(crate) struct NodeInit {
    pub inputs: crate::style::StyleInputs,
    pub parent: Option<NodeId>,
    pub route: Id,
    pub key: Option<Id>,
    pub template: TemplateId,
    pub element: ElementData,
    pub handlers: Handlers,
    pub style: Option<crate::view::StyleFacts>,
    pub decl: Option<crate::view::Decl>,
    pub owner: Id,
    pub placement: Id,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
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
            inputs,
            parent,
            route,
            key,
            template,
            element,
            handlers,
            style,
            decl,
            owner,
            placement,
            env,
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
            reference: None,
            inputs,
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
            owner,
            placement,
            env,
            held: false,
            frozen_style_parent: None,
            formatting: Default::default(),
            paint_shell: false,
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
