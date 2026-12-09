use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use crate::cx::Cx;
use crate::foundation::collections::FastMap;
use crate::foundation::id::Id;
use crate::tasks::MountedTasks;
use crate::tree::attributes::{Interactive, RootAttributes, Styled};
use crate::tree::element::ElementDeclaration;
use crate::tree::output::{FrameRegionId, OutputItem, OutputRegions};
use crate::tree::template::{
    BuildScope, ElementId, ElementTree, NodeInstance, ScopeDeclaration, ScopeKind, TemplateId,
    node_path,
};

use super::{
    ComponentInputs, FocusScopePolicy, InitialFocus, LazyBoundary, LazyContent, PopupDeclaration,
    PreparedChild, PreparedProjection, ProvidedEnvironment, View, ViewKind, ViewNode, ViewOverlay,
};

/// One traversal may take this many steps before the tree is assumed cyclic.
const BUDGET: usize = 1_000_000;

pub(crate) struct BuildSession<'build, 'context> {
    cx: &'build mut Cx<'context>,
    tree: &'build mut ElementTree,
    /// Steps left in this traversal; nested sessions start with their own.
    budget: Cell<usize>,
}

/// One pending view and the identity parent its region is declared under.
struct Pending {
    view: View,
    position: u32,
    identity_parent: Option<Id>,
    provided: Option<Rc<ProvidedEnvironment>>,
}

/// Everything a scope records besides the output it builds.
struct ScopeInfo {
    path: Id,
    parent: Id,
    identity_parent: Id,
    position: u32,
    kind: ScopeKind,
    focus: Option<FocusScopePolicy>,
    popup: Option<PopupDeclaration>,
    lazy: Option<LazyBoundary>,
    props: Option<u64>,
    instance: Option<NodeInstance>,
    env: Option<Arc<crate::env::Env>>,
    provided: Option<Rc<ProvidedEnvironment>>,
    component_inputs: ComponentInputs,
    /// The inputs to restore once this scope's subtree is declared.
    outer_inputs: ComponentInputs,
    overlay: ViewOverlay,
    permits_inner_rebuild: bool,
    owns_reads: bool,
    common: Rc<RootAttributes>,
    template: TemplateId,
    key: Option<Id>,
}

/// A scope whose children exist but whose own output does not yet.
struct Ready {
    info: ScopeInfo,
    /// Built children, in source order.
    items: Vec<OutputItem<ElementId, FrameRegionId>>,
    /// A root declared before the children were built.
    root: Option<ElementId>,
    /// Projections that belong to the scope's region.
    projections: Vec<PreparedProjection>,
    /// Projections that belong to the root's receiver.
    element_projections: Vec<PreparedProjection>,
    /// An element whose builder children are `items`.
    element: Option<Box<ElementDeclaration>>,
}

enum Step {
    Visit(Pending),
    /// Declare the innermost scope from its finished items.
    Child,
    /// Move the last finished region into the innermost scope.
    Collect,
    Inline(Rc<crate::tree::element::Span>),
    /// A provider's body is done; restore the outer environment.
    RestoreEnv(Option<Arc<crate::env::Env>>),
}

enum Entered {
    /// A finished region.
    Done(FrameRegionId),
    /// The scope waits for its children; `Step::Child` finishes it.
    Deferred(Ready),
}

impl<'build, 'context> BuildSession<'build, 'context> {
    pub(crate) fn new(cx: &'build mut Cx<'context>, tree: &'build mut ElementTree) -> Self {
        Self {
            cx,
            tree,
            budget: Cell::new(BUDGET),
        }
    }

    #[cfg(test)]
    pub(crate) fn build_child(
        &mut self,
        view: View,
        namespace: Option<Id>,
        position: u32,
    ) -> FrameRegionId {
        self.build_at_with_identity(view, position, namespace)
    }

    pub(crate) fn build_at(&mut self, view: View, position: u32) -> FrameRegionId {
        self.build_at_with_identity(view, position, None)
    }

    fn build_at_with_identity(
        &mut self,
        view: View,
        position: u32,
        identity_parent: Option<Id>,
    ) -> FrameRegionId {
        let _events = super::event::EventBuildGuard::enter();
        let mut steps = vec![Step::Visit(Pending {
            view,
            position,
            identity_parent,
            provided: None,
        })];
        let mut stack: Vec<Ready> = Vec::new();
        let mut returned = None;
        while let Some(step) = steps.pop() {
            let left = self.budget.get();
            assert!(
                left > 0,
                "view build exhausted its {BUDGET} steps; the view tree has a cycle"
            );
            self.budget.set(left - 1);
            match step {
                Step::Visit(pending) => match enter(self.cx, self.tree, pending, &mut steps) {
                    Entered::Done(region) => returned = Some(region),
                    Entered::Deferred(ready) => stack.push(ready),
                },
                Step::Child => {
                    if let Some(ready) = stack.pop() {
                        returned = Some(declare(self.cx, self.tree, ready));
                    }
                }
                Step::Collect => {
                    if let (Some(region), Some(ready)) = (returned.take(), stack.last_mut()) {
                        ready.items.push(OutputItem::Region(region));
                    }
                }
                Step::Inline(span) => {
                    if let Some(ready) = stack.last_mut() {
                        ready.items.push(OutputItem::Inline(span));
                    }
                }
                Step::RestoreEnv(environment) => self.cx.restore_env(environment),
            }
        }
        returned.unwrap_or_else(|| {
            self.tree
                .regions
                .declare(self.cx.identity_parent(), std::iter::empty(), None)
        })
    }

    pub(crate) fn rebuild(
        &mut self,
        view: View,
        scope: &BuildScope,
        scopes: &FastMap<Id, BuildScope>,
        tasks: &MountedTasks,
        regions: &OutputRegions,
    ) -> FrameRegionId {
        debug_assert_eq!(
            node_path(
                scope.identity_parent,
                view.build_key(),
                scope.position,
                view.template_id()
            ),
            scope.path
        );
        let cx = &mut *self.cx;
        let tree = &mut *self.tree;
        tree.reset();
        let build = |cx: &mut Cx<'_>| {
            cx.with_component_inputs(scope.component_inputs.clone(), |cx| {
                cx.with_scope(scope.parent, |cx| {
                    cx.with_identity_parent(Some(scope.identity_parent), |cx| {
                        BuildSession::new(cx, tree).build_at(view, scope.position)
                    })
                })
            })
        };
        let output = match &scope.env {
            Some(env) => cx.with_env(env.clone(), build),
            None => build(cx),
        };
        let mut ancestor = scope.parent;
        while let Some(outer) = scopes.get(&ancestor) {
            if regions.root(scope.output).is_none()
                || regions.root(outer.output) != regions.root(scope.output)
            {
                break;
            }
            match tree.regions.root(output) {
                Some(root) => {
                    outer.overlay.apply(tree, root);
                    tree.handlers_mut(root)
                        .bind_owner(|| tasks.scope(outer.path));
                }
                None if outer.overlay.requires_root() => tree.invalid_output = true,
                None => {}
            }
            ancestor = outer.parent;
        }
        output
    }
}

/// Queue a scope's children in source order, then the step that finishes it.
fn queue_children(
    steps: &mut Vec<Step>,
    children: Vec<PreparedChild>,
    parent: Id,
    provided: Option<Rc<ProvidedEnvironment>>,
) {
    // Pushed first, so it runs after every child and its `Collect`.
    steps.push(Step::Child);
    for child in children.into_iter().rev() {
        match child {
            PreparedChild::View(view, namespace, position) => {
                steps.push(Step::Collect);
                steps.push(Step::Visit(Pending {
                    view,
                    position,
                    identity_parent: namespace.or(Some(parent)),
                    provided: provided.clone(),
                }));
            }
            PreparedChild::Inline(span) => steps.push(Step::Inline(span)),
        }
    }
}

/// Queue a single body view, the one child a transparent scope has.
fn queue_body(
    steps: &mut Vec<Step>,
    body: View,
    parent: Id,
    provided: Option<Rc<ProvidedEnvironment>>,
) {
    steps.push(Step::Child);
    steps.push(Step::Collect);
    steps.push(Step::Visit(Pending {
        view: body,
        position: 0,
        identity_parent: Some(parent),
        provided,
    }));
}

fn deferred(ready: Ready) -> Entered {
    Entered::Deferred(ready)
}

/// Begin one scope: reuse it, or queue its children ahead of its declaration.
fn enter(
    cx: &mut Cx<'_>,
    tree: &mut ElementTree,
    pending: Pending,
    steps: &mut Vec<Step>,
) -> Entered {
    let Pending {
        mut view,
        position,
        identity_parent,
        provided: inherited,
    } = pending;
    let identity_parent = identity_parent.unwrap_or_else(|| cx.identity_parent());
    let template = view.template_id();
    let key = view.build_key();
    let path = node_path(identity_parent, key, position, template);
    let parent = cx.scope();
    let permits_inner_rebuild = view.common.interaction.handlers.is_empty();
    let props = permits_inner_rebuild
        .then(|| view.props_fingerprint())
        .flatten();
    if let ViewKind::Popup(popup) = &view.kind
        && cx
            .reuse_facts(path)
            .and_then(|facts| facts.popup)
            .is_some_and(|previous| !previous.same_descriptor(&popup.anchor))
    {
        cx.renew_subtree_tasks(path);
    }
    if matches!(view.kind, ViewKind::Component(_)) {
        view.slots = std::mem::take(&mut view.slots).supplied(parent, path);
    }
    if let ViewKind::Popup(popup) = &mut view.kind
        && let Some(mut bindings) = cx.prepare_events(path)
    {
        popup.event_dismiss =
            super::EventProps::bind_events(&popup.event_dismiss, &mut bindings, Id::str("dismiss"));
        if let Some(action) = &popup.event_dismiss {
            let action = action.clone();
            popup.on_dismiss = Some(super::Callback::new(move |reason| action.emit(reason)));
        }
        cx.stage_events(bindings);
    }
    let event_candidate = if let ViewKind::Component(component) = &view.kind
        && let Some(mut bindings) = cx.prepare_events(path)
        && let Some(prepared) = component.prepare_events(&mut bindings)
    {
        view.kind = ViewKind::Component(prepared);
        cx.stage_events(bindings);
        true
    } else {
        false
    };
    let retained = cx.reuse_instance(path);
    let same_props = || {
        retained
            .as_ref()
            .is_none_or(|previous| view.same_props(previous))
    };
    if cx.reuse(path, props, same_props) {
        if let Some(facts) = cx.reuse_facts(path) {
            if event_candidate && let Some(instance) = view.retained_instance() {
                tree.reused_instances.push((path, instance));
            }
            return Entered::Done(tree.declare_reused(path, facts));
        }
    }
    let changed_inputs = retained
        .as_ref()
        .and_then(|previous| previous.downcast_ref::<ViewNode>())
        .is_some_and(|previous| {
            previous.declaration.children != view.children
                || previous.declaration.slots != view.slots
        });
    drop(retained);
    let instance = view.retained_instance();
    let owns_reads = instance.as_ref().is_some_and(NodeInstance::can_rebuild);
    let kind = view.scope_kind();
    let focus = match &view.kind {
        ViewKind::Focus(policy) => Some(policy.clone()),
        ViewKind::Popup(popup) if popup.policy.interactive => {
            let modal_or_menu = popup.policy.modal || popup.policy.menu_navigation.is_some();
            Some(FocusScopePolicy {
                loop_focus: popup.policy.modal,
                contain_focus: modal_or_menu,
                explicit_entry: false,
                initial_focus: popup.policy.initial_focus.clone().unwrap_or_else(|| {
                    if modal_or_menu {
                        InitialFocus::First
                    } else {
                        InitialFocus::None
                    }
                }),
                restore_focus: popup.policy.restore_focus.clone(),
            })
        }
        _ => None,
    };
    let popup = match &view.kind {
        ViewKind::Popup(declaration) => Some(declaration.clone()),
        _ => None,
    };
    let lazy = match &view.kind {
        ViewKind::Lazy(declaration) => {
            let previous = cx.reuse_facts(path).and_then(|facts| facts.lazy);
            let measured = previous
                .as_ref()
                .and_then(|previous| declaration.inherit_measurements(previous));
            Some(LazyBoundary {
                pending_anchor: previous
                    .as_ref()
                    .filter(|previous| declaration.same_collection(&previous.declaration))
                    .and_then(|previous| {
                        previous.pending_anchor.clone().or_else(|| {
                            (!declaration.same(&previous.declaration))
                                .then(|| previous.content.clone())
                        })
                    }),
                declaration: declaration.clone(),
                measurements_invalid: previous
                    .as_ref()
                    .is_some_and(|previous| measured.is_some() && previous.measurements_invalid),
                pending_failure: previous
                    .as_ref()
                    .filter(|previous| declaration.same(&previous.declaration))
                    .and_then(|previous| previous.pending_failure),
                measured,
                content: previous.map_or_else(LazyContent::default, |boundary| boundary.content),
            })
        }
        _ => None,
    };
    let overlay = view.overlay();
    if !permits_inner_rebuild
        || changed_inputs
        || cx
            .reuse_facts(path)
            .is_some_and(|previous| previous.overlay != overlay)
    {
        cx.rebuild_shared_output(path);
    }
    let env = cx.env.clone();
    let provided = match &view.kind {
        ViewKind::Provider(provider, _) => {
            let previous = cx.reuse_facts(path).and_then(|facts| facts.provided);
            Some(ProvidedEnvironment::new(
                provider,
                env.clone(),
                previous.as_ref(),
            ))
        }
        _ => inherited,
    };
    let mut children = std::mem::take(&mut view.children);
    let mut supplied = std::mem::take(&mut view.slots);
    children.projection = supplied.children.projection.clone();
    supplied.children = children.clone();
    assert!(
        supplied.slots.is_empty() || matches!(view.kind, ViewKind::Component(_)),
        "named slot inputs require a component"
    );
    let component_inputs = cx.component_inputs();
    cx.set_scope(path);
    cx.begin_component();
    let info = ScopeInfo {
        path,
        parent,
        identity_parent,
        position,
        kind,
        focus,
        popup,
        lazy,
        props,
        instance,
        env,
        provided: provided.clone(),
        outer_inputs: component_inputs.clone(),
        component_inputs,
        overlay,
        permits_inner_rebuild,
        owns_reads,
        common: view.common.clone(),
        template,
        key,
    };
    let empty = |info: ScopeInfo| Ready {
        info,
        items: Vec::new(),
        root: None,
        projections: Vec::new(),
        element_projections: Vec::new(),
        element: None,
    };
    match std::mem::replace(&mut view.kind, ViewKind::Empty) {
        ViewKind::Empty => {
            let (children, projections) = children.prepare(path);
            queue_children(steps, children, path, provided);
            deferred(Ready {
                element: Some(Box::new(
                    crate::tree::element::div().column().into_declaration(),
                )),
                element_projections: projections,
                ..empty(info)
            })
        }
        ViewKind::Focus(_) => {
            let (children, projections) = children.prepare(path);
            queue_children(steps, children, path, provided);
            deferred(Ready {
                projections,
                ..empty(info)
            })
        }
        ViewKind::Element(element) => {
            let mut declaration = Rc::unwrap_or_clone(element).with_children(children);
            let (children, projections) = declaration.take_child_list().prepare(path);
            queue_children(steps, children, path, provided);
            deferred(Ready {
                element: Some(Box::new(declaration)),
                element_projections: projections,
                ..empty(info)
            })
        }
        ViewKind::Lazy(_) => {
            let content = cx
                .reuse_facts(path)
                .and_then(|facts| facts.lazy)
                .map_or_else(LazyContent::default, |boundary| boundary.content);
            queue_body(steps, content.view(), path, provided);
            deferred(Ready {
                element: Some(Box::new(
                    crate::div()
                        .column()
                        .clip(crate::Clip {
                            x: crate::Overflow::Hidden,
                            y: crate::Overflow::Scroll,
                        })
                        .sense(crate::Sense::SCROLL_OWNED)
                        .into_declaration(),
                )),
                ..empty(info)
            })
        }
        ViewKind::Popup(popup) => {
            let focusable = (popup.policy.modal || popup.policy.menu_navigation.is_some())
                && popup.policy.interactive;
            let (children, projections) = children.prepare(path);
            queue_children(steps, children, path, provided);
            deferred(Ready {
                element: Some(Box::new(
                    crate::tree::element::div()
                        .focusability(if focusable {
                            crate::input::Focusability::Programmatic
                        } else {
                            crate::input::Focusability::Auto
                        })
                        .into_declaration(),
                )),
                element_projections: projections,
                ..empty(info)
            })
        }
        #[cfg(test)]
        ViewKind::Group => {
            let (children, projections) = children.prepare(path);
            queue_children(steps, children, path, provided);
            deferred(Ready {
                projections,
                ..empty(info)
            })
        }
        #[cfg(test)]
        ViewKind::Test(test) => {
            let root = (test
                .declare
                .borrow_mut()
                .take()
                .expect("test declaration builds once"))(cx, tree);
            tree.stamp_placement(root, path);
            Entered::Done(declare(
                cx,
                tree,
                Ready {
                    root: Some(root),
                    ..empty(info)
                },
            ))
        }
        ViewKind::Component(component) => {
            // The inputs stay installed for the whole subtree: a body built later
            // (a reactive closure, a nested component) still reads `cx.children()`.
            let mut info = info;
            info.outer_inputs = cx.replace_component_inputs(supplied);
            info.component_inputs = cx.component_inputs();
            cx.record_component_execution();
            let body = component.view(cx);
            queue_body(steps, body, path, provided);
            deferred(empty(info))
        }
        ViewKind::Reactive(reactive) => {
            cx.record_component_execution();
            queue_body(steps, (reactive.build)(cx), path, provided);
            deferred(empty(info))
        }
        ViewKind::LazyContent(content) => {
            let body = content.plan.as_ref().map_or_else(
                || crate::div().width(0.0).height(0.0).into(),
                |plan| {
                    plan.view(
                        content
                            .recipe
                            .as_ref()
                            .and_then(|recipe| recipe.generation()),
                        content
                            .recipe
                            .as_ref()
                            .is_some_and(|recipe| recipe.natural_height()),
                    )
                },
            );
            queue_body(steps, body, path, provided);
            deferred(empty(info))
        }
        ViewKind::Provider(provider, child) => {
            let previous = cx.env.clone();
            let provided = provided.expect("provider environment is prepared");
            cx.set_env(Some(provided.env.clone()));
            let mut info = info;
            info.overlay
                .sources
                .extend(provider.invalidates.iter().copied());
            info.provided = Some(provided.clone());
            steps.push(Step::Child);
            steps.push(Step::RestoreEnv(previous));
            steps.push(Step::Collect);
            steps.push(Step::Visit(Pending {
                view: *child,
                position: 0,
                identity_parent: Some(path),
                provided: Some(provided),
            }));
            Entered::Deferred(empty(info))
        }
    }
}

/// Declare a scope over its finished children.
fn declare(cx: &mut Cx<'_>, tree: &mut ElementTree, ready: Ready) -> FrameRegionId {
    let Ready {
        info,
        mut items,
        mut root,
        mut projections,
        element_projections,
        element,
    } = ready;
    if let Some(declaration) = element {
        let declared = declaration.declare_with(items, element_projections, cx, tree);
        items = vec![OutputItem::Element(declared)];
        root = Some(declared);
        projections = Vec::new();
    } else if let Some(declared) = root {
        let mut children = Vec::new();
        for item in &items {
            if let OutputItem::Region(region) = item {
                children.extend(tree.regions.elements(*region));
            }
        }
        tree.children(declared, children);
        if !tree.regions.spans_in(&items).is_empty() {
            tree.invalid_output = true;
        }
        items.insert(0, OutputItem::Element(declared));
    } else if adopts(info.kind)
        && let Some(OutputItem::Region(body)) = items.first()
    {
        root = tree.regions.root(*body);
    }
    if let Some(root) = root {
        info.common.apply(tree, root);
    } else if !info.common.is_empty() {
        tree.invalid_output = true;
    }
    let output = tree.regions.declare(info.path, items, root);
    tree.regions.set_projections(output, projections);
    let reads = cx.end_component(info.owns_reads);
    if let Some(root) = root {
        tree.handlers_mut(root).bind_owner(|| cx.tasks());
        tree.set_env_if_absent(root, info.env.clone());
        if owns_root(info.kind) {
            #[cfg(test)]
            let stamped = true;
            #[cfg(not(test))]
            let stamped = info.kind != ScopeKind::Element;
            if stamped {
                tree.stamp_root(root, info.template, info.key);
            }
            tree.stamp_placement(root, info.path);
        }
    }
    for element in tree.regions.elements(output) {
        tree.add_style_sources(element, &info.overlay.sources);
    }
    tree.scopes.push(ScopeDeclaration {
        path: info.path,
        parent: info.parent,
        identity_parent: info.identity_parent,
        position: info.position,
        kind: info.kind,
        focus: info.focus,
        popup: info.popup,
        lazy: info.lazy,
        props: info.props,
        instance: info.instance,
        deps: reads.all,
        own_deps: reads.own,
        env: info.env,
        provided: info.provided,
        component_inputs: info.component_inputs,
        output,
        overlay: info.overlay,
        permits_inner_rebuild: info.permits_inner_rebuild,
    });
    cx.set_scope(info.parent);
    cx.replace_component_inputs(info.outer_inputs);
    output
}

/// A transparent scope whose single body region becomes its own output.
fn adopts(kind: ScopeKind) -> bool {
    matches!(
        kind,
        ScopeKind::Component | ScopeKind::Reactive | ScopeKind::Provider | ScopeKind::LazyContent
    )
}

/// A scope that declares its own element root.
fn owns_root(kind: ScopeKind) -> bool {
    #[cfg(test)]
    if kind == ScopeKind::Test {
        return true;
    }
    matches!(
        kind,
        ScopeKind::Element | ScopeKind::Popup | ScopeKind::LazyViewport | ScopeKind::Empty
    )
}
