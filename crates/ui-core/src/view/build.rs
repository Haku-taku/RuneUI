use crate::cx::Cx;
use crate::foundation::collections::FastMap;
use crate::foundation::id::Id;
use crate::tasks::MountedTasks;
use crate::tree::attributes::{Interactive, ParentElement, Styled};
use crate::tree::output::{FrameRegionId, OutputItem};
use crate::tree::template::{BuildScope, ElementId, ElementTree, ScopeDeclaration, node_path};

use super::{View, ViewKind, ViewNode};

enum Frame {
    Visit { view: View, position: u32, identity_parent: Option<Id>, provided: Option<std::rc::Rc<super::ProvidedEnvironment>> },
    Finish { path: Id, parent: Id, identity_parent: Id, position: u32, kind: crate::tree::template::ScopeKind, focus: Option<super::FocusScopePolicy>, popup: Option<super::PopupDeclaration>, lazy: Option<super::LazyBoundary>, props: Option<u64>, instance: Option<crate::tree::template::NodeInstance>, env: Option<std::sync::Arc<crate::env::Env>>, provided: Option<std::rc::Rc<super::ProvidedEnvironment>>, component_inputs: super::ComponentInputs, overlay: super::ViewOverlay, permits_inner_rebuild: bool, owns_reads: bool, common: std::rc::Rc<crate::tree::attributes::RootAttributes>, template: crate::tree::template::TemplateId, key: Option<Id>, items: Vec<OutputItem<ElementId, FrameRegionId>>, root: Option<ElementId>, projections: Vec<super::PreparedProjection>, children: Vec<super::PreparedChild>, restore_env: Option<std::sync::Arc<crate::env::Env>> },
    ExitScope { path: Id, owns_reads: bool },
    ExitProvider { environment: Option<std::sync::Arc<crate::env::Env>> },
    Commit { path: Id, parent: Id, identity_parent: Id, position: u32, kind: crate::tree::template::ScopeKind, focus: Option<super::FocusScopePolicy>, popup: Option<super::PopupDeclaration>, lazy: Option<super::LazyBoundary>, props: Option<u64>, instance: Option<crate::tree::template::NodeInstance>, env: Option<std::sync::Arc<crate::env::Env>>, provided: Option<std::rc::Rc<super::ProvidedEnvironment>>, component_inputs: super::ComponentInputs, overlay: super::ViewOverlay, permits_inner_rebuild: bool, common: std::rc::Rc<crate::tree::attributes::RootAttributes>, template: crate::tree::template::TemplateId, key: Option<Id>, items: Vec<OutputItem<ElementId, FrameRegionId>>, root: Option<ElementId>, projections: Vec<super::PreparedProjection> },
}

pub(crate) struct BuildSession<'build, 'context> {
    cx: &'build mut Cx<'context>,
    tree: &'build mut ElementTree,
}

impl<'build, 'context> BuildSession<'build, 'context> {
    pub(crate) fn new(cx: &'build mut Cx<'context>, tree: &'build mut ElementTree) -> Self {
        Self { cx, tree }
    }

    pub(crate) fn build_child(&mut self, view: View, namespace: Option<Id>, position: u32) -> FrameRegionId {
        self.build_at_with_identity(view, position, namespace)
    }

    pub(crate) fn build_at(&mut self, view: View, position: u32) -> FrameRegionId {
        self.build_at_with_identity(view, position, None)
    }

    fn build_at_with_identity(&mut self, view: View, position: u32, identity_parent: Option<Id>) -> FrameRegionId {
        let _events = super::event::EventBuildGuard::enter();
        let mut frames = vec![Frame::Visit { view, position, identity_parent, provided: None }];
        let mut returned = None;
        let mut completed = None;
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit { view, position, identity_parent, provided } => {
                    if let Some(output) = self.visit(view, position, identity_parent, provided, &mut frames) {
                        returned = Some(output);
                    }
                }
                Frame::Finish { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs, overlay, permits_inner_rebuild, owns_reads, common, template, key, mut items, root, projections, children, restore_env } => {
                    if let Some(child) = completed.take() { items.push(OutputItem::Region(child)); }
                    if let Some(root) = root { common.apply(self.tree, root); } else if !common.is_empty() { self.tree.invalid_output = true; }
                    for child in children.into_iter().rev() { if let super::PreparedChild::View(view, identity_parent, position) = child { frames.push(Frame::Visit { view, position, identity_parent, provided: provided.clone() }); } }
                    if let Some(root) = root { self.tree.handlers_mut(root).bind_owner(|| self.cx.tasks()); self.tree.set_env_if_absent(root, env.clone()); self.tree.stamp_placement(root, path); }
                    frames.push(Frame::Commit { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs, overlay, permits_inner_rebuild, common, template, key, items, root, projections });
                    frames.push(Frame::ExitScope { path, owns_reads });
                    self.cx.restore_env(restore_env);
                }
                Frame::ExitScope { path, owns_reads } => {
                    let reads = self.cx.with_scope(path, |cx| cx.end_component(owns_reads));
                    if let Some(Frame::Commit { path: commit_path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs, overlay, permits_inner_rebuild, common, template, key, items, root, projections }) = frames.pop() {
                        debug_assert_eq!(path, commit_path);
                        let output = self.tree.regions.declare(commit_path, items, root);
                        self.tree.regions.set_projections(output, projections);
                        if let Some(root) = root {
                            common.apply(self.tree, root);
                            self.tree.set_env_if_absent(root, env.clone());
                            if kind == crate::tree::template::ScopeKind::Element { self.tree.stamp_root(root, template, key); }
                            self.tree.stamp_placement(root, commit_path);
                        }
                        for element in self.tree.regions.elements(output) { self.tree.add_style_sources(element, &overlay.sources); }
                        self.tree.scopes.push(ScopeDeclaration { path: commit_path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, deps: reads.all, own_deps: reads.own, env, provided, component_inputs, output, overlay, permits_inner_rebuild });
                        completed = Some(output);
                    }
                }
                Frame::ExitProvider { environment } => self.cx.restore_env(environment),
                Frame::Commit { .. } => unreachable!("commit is consumed by ExitScope"),
                    let output = self.tree.regions.declare(path, items, root);
                    self.tree.regions.set_projections(output, projections);
                    let reads = self.cx.with_scope(path, |cx| cx.end_component(owns_reads));
                    if let Some(root) = root { self.tree.handlers_mut(root).bind_owner(|| self.cx.tasks()); self.tree.set_env_if_absent(root, self.cx.env.clone()); if kind == crate::tree::template::ScopeKind::Element { self.tree.stamp_root(root, template, key); } self.tree.stamp_placement(root, path); }
                    for element in self.tree.regions.elements(output) { self.tree.add_style_sources(element, &overlay.sources); }
                    self.tree.scopes.push(ScopeDeclaration { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, deps: reads.all, own_deps: reads.own, env, provided, component_inputs, output, overlay, permits_inner_rebuild });
                    returned = Some(output);
                    self.cx.restore_env(restore_env);
                }
            }
        }
        returned.unwrap_or_else(|| self.tree.regions.declare(self.cx.identity_parent(), std::iter::empty(), None))
    }

    fn visit(&mut self, mut view: View, position: u32, identity_parent: Option<Id>, inherited: Option<std::rc::Rc<super::ProvidedEnvironment>>, frames: &mut Vec<Frame>) -> Option<FrameRegionId> {
        let cx = &mut *self.cx;
        let tree = &mut *self.tree;
        let identity_parent = identity_parent.unwrap_or_else(|| cx.identity_parent());
        let template = view.template_id();
        let key = view.build_key();
        let path = node_path(identity_parent, key, position, template);
        let parent = cx.scope();
        let permits_inner_rebuild = view.common.interaction.handlers.is_empty();
        let props = permits_inner_rebuild.then(|| view.props_fingerprint()).flatten();
        if let ViewKind::Popup(popup) = &view.kind
            && cx.reuse_facts(path).and_then(|facts| facts.popup).is_some_and(|previous| !previous.same_descriptor(&popup.anchor)) {
            cx.renew_subtree_tasks(path);
        }
        if matches!(view.kind, ViewKind::Component(_)) { view.slots = view.slots.supplied(parent, path); }
        if let ViewKind::Popup(popup) = &mut view.kind && let Some(mut bindings) = cx.prepare_events(path) {
            popup.event_dismiss = super::EventProps::bind_events(&popup.event_dismiss, &mut bindings, Id::str("dismiss"));
            if let Some(action) = &popup.event_dismiss { let action = action.clone(); popup.on_dismiss = Some(super::Callback::new(move |reason| action.emit(reason))); }
            cx.stage_events(bindings);
        }
        let event_candidate = if let ViewKind::Component(component) = &view.kind && let Some(mut bindings) = cx.prepare_events(path) && let Some(prepared) = component.prepare_events(&mut bindings) {
            view.kind = ViewKind::Component(prepared); cx.stage_events(bindings); true
        } else { false };
        let retained = cx.reuse_instance(path);
        let same_props = || retained.as_ref().is_none_or(|previous| view.same_props(previous));
        if cx.reuse(path, props, same_props) {
            if let Some(facts) = cx.reuse_facts(path) {
                if event_candidate && let Some(instance) = view.retained_instance() { tree.reused_instances.push((path, instance)); }
                return Some(tree.declare_reused(path, facts));
            }
        }
        let changed_inputs = retained.as_ref().and_then(|previous| previous.downcast_ref::<ViewNode>()).is_some_and(|previous| previous.declaration.children != view.children || previous.declaration.slots != view.slots);
        drop(retained);
        let instance = view.retained_instance();
        let owns_reads = instance.as_ref().is_some_and(crate::tree::template::NodeInstance::can_rebuild);
        let kind = view.scope_kind();
        let focus = match &view.kind {
            ViewKind::Focus(policy) => Some(policy.clone()),
            ViewKind::Popup(popup) if popup.policy.interactive => Some(super::FocusScopePolicy { loop_focus: popup.policy.modal, contain_focus: popup.policy.modal || popup.policy.menu_navigation.is_some(), initial_focus: popup.policy.initial_focus.clone().unwrap_or_else(|| if popup.policy.modal || popup.policy.menu_navigation.is_some() { super::InitialFocus::First } else { super::InitialFocus::None }), restore_focus: popup.policy.restore_focus.clone() }),
            _ => None,
        };
        let popup = match &view.kind { ViewKind::Popup(declaration) => Some(declaration.clone()), _ => None };
        let lazy = match &view.kind { ViewKind::Lazy(declaration) => {
            let previous = cx.reuse_facts(path).and_then(|facts| facts.lazy);
            let measured = previous.as_ref().and_then(|previous| declaration.inherit_measurements(previous));
            Some(super::LazyBoundary { pending_anchor: previous.as_ref().filter(|previous| declaration.same_collection(&previous.declaration)).and_then(|previous| previous.pending_anchor.clone().or_else(|| (!declaration.same(&previous.declaration)).then(|| previous.content.clone()))), declaration: declaration.clone(), measurements_invalid: previous.as_ref().is_some_and(|previous| measured.is_some() && previous.measurements_invalid), pending_failure: previous.as_ref().filter(|previous| declaration.same(&previous.declaration)).and_then(|previous| previous.pending_failure), measured, content: previous.map_or_else(super::LazyContent::default, |boundary| boundary.content) })
        }, _ => None };
        let overlay = view.overlay();
        if !permits_inner_rebuild || changed_inputs || cx.reuse_facts(path).is_some_and(|previous| previous.overlay != overlay) { cx.rebuild_shared_output(path); }
        let env = cx.env.clone();
        let provided = match &view.kind { ViewKind::Provider(provider, _) => { let previous = cx.reuse_facts(path).and_then(|facts| facts.provided); Some(super::ProvidedEnvironment::new(provider, env.clone(), previous.as_ref())) }, _ => inherited };
        let mut children = std::mem::take(&mut view.children);
        let mut supplied = std::mem::take(&mut view.slots);
        children.projection = supplied.children.projection.clone(); supplied.children = children.clone();
        assert!(supplied.slots.is_empty() || matches!(view.kind, ViewKind::Component(_)), "named slot inputs require a component");
        let component_inputs = cx.component_inputs();
        cx.with_scope(path, |cx| cx.begin_component());
        let scope_inputs = component_inputs.clone();
        let (items, root, projections) = match view.kind {
            ViewKind::Focus(_) => { let (prepared, projections) = children.prepare(path); frames.push(Frame::Finish { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs: scope_inputs, overlay, permits_inner_rebuild, owns_reads, common: view.common.clone(), template, key, items: Vec::new(), root: None, projections, children: prepared, restore_env: None }); return None; }
            ViewKind::Lazy(_) => { let content = cx.reuse_facts(path).and_then(|facts| facts.lazy).map_or_else(super::LazyContent::default, |boundary| boundary.content); let root = crate::div().column().clip(crate::Clip { x: crate::Overflow::Hidden, y: crate::Overflow::Scroll }).sense(crate::Sense::SCROLL_OWNED).child(content.view()).into_declaration().declare(cx, tree); (vec![OutputItem::Element(root)], Some(root), Vec::new()) }
            ViewKind::LazyContent(content) => { let declaration = content.plan.as_ref().map_or_else(|| crate::div().width(0.0).height(0.0).into(), |plan| plan.view(content.recipe.as_ref().and_then(|recipe| recipe.generation()), content.recipe.as_ref().is_some_and(|recipe| recipe.natural_height()))); frames.push(Frame::Finish { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs, overlay, permits_inner_rebuild, owns_reads, common: view.common.clone(), template, key, items: Vec::new(), root: None, projections: Vec::new(), children: Vec::new(), restore_env: None }); frames.push(Frame::Visit { view: declaration, position: 0, identity_parent: None, provided: None }); return None; }
            ViewKind::Popup(ref popup) => { let mut declaration = crate::tree::element::div().focusability(if (popup.policy.modal || popup.policy.menu_navigation.is_some()) && popup.policy.interactive { crate::input::Focusability::Programmatic } else { crate::input::Focusability::None }).child(children); let root = declaration.into_declaration().declare(cx, tree); tree.stamp_root(root, template, key); (vec![OutputItem::Element(root)], Some(root), Vec::new()) }
            #[cfg(test)] ViewKind::Group => Self::declare_group(cx, tree, children),
            #[cfg(test)] ViewKind::Test(test) => { let root = (test.declare.borrow_mut().take().expect("test declaration builds once"))(cx, tree); (vec![OutputItem::Element(root)], Some(root), Vec::new()) }
            ViewKind::Empty => { let declaration = crate::tree::element::div().column().into_declaration(); let root = declaration.declare(cx, tree); let (prepared, projections) = children.prepare(path); frames.push(Frame::Finish { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs: scope_inputs, overlay, permits_inner_rebuild, owns_reads, common: view.common.clone(), template, key, items: vec![OutputItem::Element(root)], root: Some(root), projections, children: prepared, restore_env: None }); return None; }
            ViewKind::Element(element) => { let declaration = std::rc::Rc::unwrap_or_clone(element).with_children(children); let root = declaration.declare(cx, tree); (vec![OutputItem::Element(root)], Some(root), Vec::new()) }
            ViewKind::Component(component) => { let output = cx.with_component_inputs(supplied, |cx| { cx.record_component_execution(); component.view(cx) }); frames.push(Frame::Finish { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs, overlay, permits_inner_rebuild, owns_reads, common: view.common.clone(), template, key, items: Vec::new(), root: None, projections: Vec::new(), children: vec![super::PreparedChild::View(output, None, 0)], restore_env: None }); return None; }
            ViewKind::Reactive(reactive) => { cx.record_component_execution(); let output = (reactive.build)(cx); frames.push(Frame::Finish { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided, component_inputs, overlay, permits_inner_rebuild, owns_reads, common: view.common.clone(), template, key, items: Vec::new(), root: None, projections: Vec::new(), children: vec![super::PreparedChild::View(output, None, 0)], restore_env: None }); return None; }
            ViewKind::Provider(provider, child) => { let previous = cx.env.clone(); let provided = provided.expect("provider environment is prepared"); cx.set_env(Some(provided.env.clone())); let mut overlay = overlay; overlay.sources.extend(provider.invalidates); frames.push(Frame::Finish { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, env, provided: Some(provided.clone()), component_inputs, overlay, permits_inner_rebuild, owns_reads, common: view.common.clone(), template, key, items: Vec::new(), root: None, projections: Vec::new(), children: vec![super::PreparedChild::View(*child, None, 0)], restore_env: previous }); return None; }
        };
        let root = root;
        if let Some(root) = root { view.common.apply(tree, root); } else if !view.common.is_empty() { tree.invalid_output = true; }
        let output = tree.regions.declare(path, items, root);
        tree.regions.set_projections(output, projections);
        let reads = cx.with_scope(path, |cx| cx.end_component(owns_reads));
        if let Some(root) = root { tree.handlers_mut(root).bind_owner(|| cx.tasks()); tree.set_env_if_absent(root, cx.env.clone()); tree.stamp_placement(root, path); }
        let scope = ScopeDeclaration { path, parent, identity_parent, position, kind, focus, popup, lazy, props, instance, deps: reads.all, own_deps: reads.own, env, provided, component_inputs, output, overlay, permits_inner_rebuild };
        tree.scopes.push(scope);
        Some(output)
    }

    fn declare_group(cx: &mut Cx<'_>, tree: &mut ElementTree, children: super::Children) -> (Vec<OutputItem<ElementId, FrameRegionId>>, Option<ElementId>, Vec<super::PreparedProjection>) {
        let (children, projections) = children.prepare(cx.scope());
        let items = children.into_iter().map(|child| match child { super::PreparedChild::View(view, namespace, position) => OutputItem::Region(BuildSession::new(cx, tree).build_child(view, namespace, position)), super::PreparedChild::Inline(span) => OutputItem::Inline(span) }).collect();
        (items, None, projections)
    }

    pub(crate) fn rebuild(&mut self, view: View, scope: &BuildScope, scopes: &FastMap<Id, BuildScope>, tasks: &MountedTasks, regions: &crate::tree::output::OutputRegions) -> FrameRegionId {
        debug_assert_eq!(node_path(scope.identity_parent, view.build_key(), scope.position, view.template_id()), scope.path);
        let cx = &mut *self.cx; let tree = &mut *self.tree; tree.reset();
        let build = |cx: &mut Cx<'_>| cx.with_component_inputs(scope.component_inputs.clone(), |cx| cx.with_scope(scope.parent, |cx| cx.with_identity_parent(Some(scope.identity_parent), |cx| BuildSession::new(cx, tree).build_at(view, scope.position))));
        let output = match &scope.env { Some(env) => cx.with_env(env.clone(), build), None => build(cx) };
        let mut ancestor = scope.parent;
        while let Some(outer) = scopes.get(&ancestor) { if regions.root(scope.output).is_none() || regions.root(outer.output) != regions.root(scope.output) { break; } match tree.regions.root(output) { Some(root) => { outer.overlay.apply(tree, root); tree.handlers_mut(root).bind_owner(|| tasks.scope(outer.path)); }, None if outer.overlay.requires_root() => tree.invalid_output = true, None => {} } ancestor = outer.parent; }
        output
    }
}
