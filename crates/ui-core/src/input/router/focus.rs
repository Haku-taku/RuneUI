use std::rc::Weak;

use crate::foundation::collections::FastMap;
use crate::foundation::id::NodeId;
use crate::input::Focusability;
use crate::input::sense::Sense;
use crate::tree::reconcile::{FocusScopeId, FocusScopeInfo, Reconciler};
use crate::tree::reference::MountedTarget;
use crate::view::{InitialFocus, RestoreFocus};

use super::Router;

#[derive(Default)]
pub(super) struct FocusScopes {
    runtime: Weak<()>,
    active: Vec<FocusScopeId>,
    last: FastMap<FocusScopeId, NodeId>,
    history: Vec<FocusHistory>,
}

struct FocusHistory {
    mount: FocusScopeId,
    parent: Option<FocusScopeId>,
    return_to: ReturnFocus,
    focused: bool,
}

enum ReturnFocus {
    None,
    Previous(Option<NodeId>),
    Target {
        target: Option<MountedTarget>,
        previous: Option<NodeId>,
    },
}

impl FocusScopes {
    fn update(&mut self, scopes: &[FocusScopeInfo<'_>]) {
        self.active.retain(|mount| {
            scopes.iter().any(|scope| {
                scope.mount == *mount && scope.policy.contain_focus && scope.constraint_active
            })
        });
        self.last
            .retain(|mount, _| scopes.iter().any(|scope| scope.mount == *mount));
        for scope in scopes
            .iter()
            .filter(|scope| scope.policy.contain_focus && scope.constraint_active)
        {
            if self.active.contains(&scope.mount) {
                continue;
            }
            let position = self
                .active
                .iter()
                .position(|mount| within_scope(scopes, *mount, scope.mount))
                .unwrap_or(self.active.len());
            self.active.insert(position, scope.mount);
        }
        self.active.sort_by_key(|mount| mount.activation);
    }

    fn allows(&self, scopes: &[FocusScopeInfo<'_>], target: NodeId) -> bool {
        let Some(mut mount) = self.active.last().copied() else {
            return true;
        };
        loop {
            let Some(scope) = scopes.iter().find(|scope| scope.mount == mount) else {
                return false;
            };
            if scope.constraint_active
                && scope.policy.contain_focus
                && !scope.members.contains(&target)
            {
                return false;
            }
            match scope.parent {
                Some(parent) => mount = parent,
                None => return true,
            }
        }
    }

    fn remember(&mut self, scopes: &[FocusScopeInfo<'_>], target: Option<NodeId>) {
        for history in &mut self.history {
            if let Some(scope) = scopes.iter().find(|scope| scope.mount == history.mount) {
                history.focused = target.is_some_and(|target| scope.members.contains(&target));
            } else if target.is_some() {
                history.focused = false;
            }
        }
        let Some(target) = target else { return };
        for scope in scopes
            .iter()
            .filter(|scope| scope.members.contains(&target))
        {
            self.last.insert(scope.mount, target);
        }
    }

    fn return_target(
        &self,
        reconciler: &Reconciler,
        scopes: &[FocusScopeInfo<'_>],
    ) -> Option<NodeId> {
        let removed = |history: &&FocusHistory| {
            history.focused
                && !matches!(history.return_to, ReturnFocus::None)
                && !scopes.iter().any(|scope| scope.mount == history.mount)
        };
        let mut history = self.history.iter().filter(removed).max_by_key(|history| {
            let mut depth = 0;
            let mut parent = history.parent;
            while let Some(mount) = parent {
                depth += 1;
                parent = self
                    .history
                    .iter()
                    .find(|entry| entry.mount == mount)
                    .and_then(|entry| entry.parent);
            }
            depth
        })?;
        loop {
            let candidate = match &history.return_to {
                ReturnFocus::None => None,
                ReturnFocus::Previous(previous) => *previous,
                ReturnFocus::Target { target, previous } => target
                    .as_ref()
                    .and_then(|target| match reconciler.resolve_target(target) {
                        Ok(target) => Some(target),
                        Err(error) => {
                            log::warn!("focus return target: {error}");
                            None
                        }
                    })
                    .filter(|target| {
                        eligible(reconciler, *target, false) && self.allows(scopes, *target)
                    })
                    .or(*previous),
            };
            if let Some(target) = candidate
                && eligible(reconciler, target, false)
                && self.allows(scopes, target)
            {
                return Some(target);
            }
            history = self
                .history
                .iter()
                .find(|entry| Some(entry.mount) == history.parent)?;
        }
    }
}

fn within_scope(
    scopes: &[FocusScopeInfo<'_>],
    mut mount: FocusScopeId,
    outer: FocusScopeId,
) -> bool {
    loop {
        if mount == outer {
            return true;
        }
        match scopes
            .iter()
            .find(|scope| scope.mount == mount)
            .and_then(|scope| scope.parent)
        {
            Some(parent) => mount = parent,
            None => return false,
        }
    }
}

impl Router {
    /// Settle committed scope policies and explicit requests against the laid-out tree.
    #[doc(hidden)]
    pub fn settle_focus(
        &mut self,
        reconciler: &Reconciler,
        requests: impl IntoIterator<Item = NodeId>,
    ) -> bool {
        let previous = (self.focused, self.focus_visible);
        let runtime_changed = !self
            .focus_scopes
            .runtime
            .ptr_eq(&reconciler.focus_runtime());
        self.reset_focus_runtime(reconciler);
        let scopes = reconciler.focus_scopes();
        self.focus_scopes.update(&scopes);
        let returning = self.focus_scopes.return_target(reconciler, &scopes);
        let (retained, mut retired): (Vec<_>, Vec<_>) = self
            .focus_scopes
            .history
            .drain(..)
            .partition(|history| scopes.iter().any(|scope| scope.mount == history.mount));
        self.focus_scopes.history = retained;
        let mut entering = None;
        let order = document_order(reconciler);
        for scope in &scopes {
            if self
                .focus_scopes
                .history
                .iter()
                .any(|history| history.mount == scope.mount)
            {
                continue;
            }
            let previous = if let Some(position) = retired
                .iter()
                .position(|history| history.mount.region == scope.mount.region && history.focused)
            {
                match retired.remove(position).return_to {
                    ReturnFocus::None => None,
                    ReturnFocus::Previous(previous) | ReturnFocus::Target { previous, .. } => {
                        previous
                    }
                }
            } else {
                self.focused
            };
            let return_to = match &scope.policy.restore_focus {
                RestoreFocus::None => ReturnFocus::None,
                RestoreFocus::Previous => ReturnFocus::Previous(previous),
                RestoreFocus::Target(reference) => ReturnFocus::Target {
                    target: match reconciler.capture_target(reference) {
                        Ok(target) => Some(target),
                        Err(error) => {
                            log::warn!("focus return target at entry: {error}");
                            None
                        }
                    },
                    previous,
                },
            };
            self.focus_scopes.history.push(FocusHistory {
                mount: scope.mount,
                parent: scope.parent,
                return_to,
                focused: self
                    .focused
                    .is_some_and(|target| scope.members.contains(&target)),
            });
            if scope.policy.contain_focus && !scope.constraint_active {
                continue;
            }
            let target = scope
                .initial_target
                .filter(|target| eligible(reconciler, *target, false))
                .or_else(|| match &scope.policy.initial_focus {
                    InitialFocus::None => None,
                    InitialFocus::First => order
                        .iter()
                        .copied()
                        .find(|target| {
                            scope.members.contains(target)
                                && eligible(reconciler, *target, true)
                                && self.focus_scopes.allows(&scopes, *target)
                        })
                        .or_else(|| {
                            scope
                                .fallback
                                .filter(|target| eligible(reconciler, *target, false))
                        }),
                    InitialFocus::Target(reference) => match reconciler.resolve(reference) {
                        Ok(target)
                            if scope.members.contains(&target)
                                && eligible(reconciler, target, false) =>
                        {
                            Some(target)
                        }
                        Ok(_) => {
                            log::warn!("focus entry target is outside its scope or ineligible");
                            None
                        }
                        Err(error) => {
                            log::warn!("focus entry target: {error}");
                            None
                        }
                    },
                });
            if let Some(target) = target
                && self.focus_scopes.allows(&scopes, target)
            {
                entering = Some(target);
            }
        }
        let explicit = requests
            .into_iter()
            .filter(|target| {
                eligible(reconciler, *target, false) && self.focus_scopes.allows(&scopes, *target)
            })
            .last();
        if let Some(target) = explicit.or(entering).or(returning) {
            if self.focused != Some(target) {
                self.keyboard_press = None;
            }
            self.focused = Some(target);
            self.focus_visible = true;
        }
        self.refresh_focus_policy(reconciler);
        if let Some((root, forward)) = self.menu_focus_exit.take()
            && !reconciler.accepts_input(root)
        {
            self.focus_step(reconciler, forward);
        }
        let changed = (runtime_changed && self.focused.is_some())
            || previous != (self.focused, self.focus_visible);
        if changed {
            self.reset_clicks();
        }
        self.prune_clicks(reconciler);
        self.prune_input(reconciler);
        self.settle_embedded(reconciler);
        changed
    }

    fn reset_focus_runtime(&mut self, reconciler: &Reconciler) {
        let runtime = reconciler.focus_runtime();
        if !self.focus_scopes.runtime.ptr_eq(&runtime) {
            self.focus_scopes = FocusScopes {
                runtime,
                ..FocusScopes::default()
            };
            self.keyboard_press = None;
            self.focused = None;
            self.focus_visible = false;
            self.menu_focus_exit = None;
        }
    }

    pub(super) fn refresh_focus_policy(&mut self, reconciler: &Reconciler) {
        self.reset_focus_runtime(reconciler);
        let scopes = reconciler.focus_scopes();
        self.focus_scopes.update(&scopes);
        if let Some(target) = self.focused
            && eligible(reconciler, target, false)
            && self.focus_scopes.allows(&scopes, target)
        {
            self.focus_scopes.remember(&scopes, Some(target));
            return;
        }
        let target = self.focus_scopes.active.last().and_then(|mount| {
            self.focus_scopes
                .last
                .get(mount)
                .copied()
                .filter(|target| {
                    eligible(reconciler, *target, false)
                        && self.focus_scopes.allows(&scopes, *target)
                })
                .or_else(|| {
                    let scope = scopes.iter().find(|scope| scope.mount == *mount)?;
                    if !scope.automatic_entry {
                        return None;
                    }
                    scope
                        .initial_target
                        .filter(|target| eligible(reconciler, *target, false))
                        .or_else(|| {
                            document_order(reconciler).into_iter().find(|target| {
                                eligible(reconciler, *target, true)
                                    && self.focus_scopes.allows(&scopes, *target)
                            })
                        })
                        .or_else(|| {
                            scope
                                .fallback
                                .filter(|target| eligible(reconciler, *target, false))
                        })
                })
        });
        if self.focused != target {
            self.keyboard_press = None;
        }
        self.focused = target;
        self.focus_scopes.remember(&scopes, target);
        if target.is_none() {
            self.focus_visible = false;
        }
    }

    pub(super) fn request_focus(
        &mut self,
        reconciler: &Reconciler,
        target: Option<NodeId>,
        visible: bool,
    ) -> bool {
        let scopes = reconciler.focus_scopes();
        match target {
            Some(target)
                if !eligible(reconciler, target, false)
                    || !self.focus_scopes.allows(&scopes, target) =>
            {
                return false;
            }
            None if !self.focus_scopes.active.is_empty() => return false,
            _ => {}
        }
        let changed = self.focused != target;
        if self.focused != target {
            self.keyboard_press = None;
        }
        self.focused = target;
        self.focus_visible = target.is_some() && visible;
        if target.is_none() {
            for history in &mut self.focus_scopes.history {
                history.focused = false;
            }
        }
        self.focus_scopes.remember(&scopes, target);
        self.sync_embedded_focus(reconciler);
        changed
    }

    pub(super) fn focus_step(&mut self, reconciler: &Reconciler, forward: bool) -> bool {
        let scopes = reconciler.focus_scopes();
        let looping = self.focused.and_then(|target| {
            scopes.iter().rev().find(|scope| {
                scope.policy.loop_focus
                    && scope.members.contains(&target)
                    && self
                        .focus_scopes
                        .active
                        .last()
                        .is_none_or(|active| within_scope(&scopes, scope.mount, *active))
            })
        });
        let order = document_order(reconciler);
        let stops: Vec<_> = order
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, target)| {
                eligible(reconciler, *target, true)
                    && self.focus_scopes.allows(&scopes, *target)
                    && looping.is_none_or(|scope| scope.members.contains(target))
            })
            .collect();
        let current = self
            .focused
            .and_then(|target| order.iter().position(|id| *id == target));
        let next = if forward {
            stops
                .iter()
                .find(|(position, _)| current.is_none_or(|current| *position > current))
        } else {
            stops
                .iter()
                .rev()
                .find(|(position, _)| current.is_none_or(|current| *position < current))
        };
        let wraps = looping.is_some() || self.focus_scopes.active.is_empty();
        let next = next.or_else(|| {
            wraps
                .then(|| if forward { stops.first() } else { stops.last() })
                .flatten()
        });
        next.is_some_and(|(_, next)| self.request_focus(reconciler, Some(*next), true))
    }

    pub(super) fn menu_navigate(
        &mut self,
        reconciler: &Reconciler,
        event: &crate::Event,
        root: NodeId,
        key: crate::Key,
    ) {
        use crate::Key;
        use crate::input::handlers::{EventCtx, EventKind};

        let scopes = reconciler.focus_scopes();
        let stops: Vec<_> = document_order(reconciler)
            .into_iter()
            .filter(|target| {
                reconciler.element_within(*target, root)
                    && eligible(reconciler, *target, true)
                    && self.focus_scopes.allows(&scopes, *target)
            })
            .collect();
        let position = self
            .focused
            .and_then(|target| stops.iter().position(|id| *id == target));
        let next = match key {
            Key::Home => stops.first(),
            Key::End => stops.last(),
            Key::Down => position
                .and_then(|index| stops.get(index + 1))
                .or_else(|| stops.first()),
            Key::Up => position
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| stops.get(index))
                .or_else(|| stops.last()),
            Key::Enter | Key::Space => {
                if let Some(target) = self.focused.filter(|target| stops.contains(target))
                    && let Some(node) = reconciler.node(target)
                {
                    let mut context = EventCtx::new(event, target, None);
                    context.modifiers = self.modifiers;
                    context.locate(reconciler);
                    node.handlers.dispatch(EventKind::Activate, &mut context);
                }
                None
            }
            _ => None,
        };
        if let Some(target) = next {
            self.request_focus(reconciler, Some(*target), true);
        }
    }
}

pub(super) fn focusable_ancestor(reconciler: &Reconciler, start: NodeId) -> Option<NodeId> {
    let mut current = Some(start);
    while let Some(target) = current {
        let node = reconciler.node(target)?;
        if eligible(reconciler, target, false) {
            return Some(target);
        }
        current = node.parent;
    }
    None
}

fn eligible(reconciler: &Reconciler, target: NodeId, sequential: bool) -> bool {
    let Some(node) = reconciler.node(target) else {
        return false;
    };
    let interaction = &node.element.interaction;
    let allowed = match interaction.focusability {
        Focusability::Auto => interaction.sense.contains(Sense::FOCUSABLE),
        Focusability::None => false,
        Focusability::Programmatic => !sequential,
        Focusability::Sequential => true,
    };
    if !allowed || !node.element.state.layout.has_box || !reconciler.accepts_input(target) {
        return false;
    }
    let mut current = Some(target);
    while let Some(target) = current {
        let Some(node) = reconciler.node(target) else {
            return false;
        };
        if node.element.paint.hidden {
            return false;
        }
        if Some(target) == reconciler.root() {
            return true;
        }
        current = node.parent;
    }
    false
}

fn document_order(reconciler: &Reconciler) -> Vec<NodeId> {
    let mut pending: Vec<_> = reconciler.root().into_iter().collect();
    let mut order = Vec::new();
    while let Some(target) = pending.pop() {
        let Some(node) = reconciler.node(target) else {
            continue;
        };
        if node.held {
            continue;
        }
        order.push(target);
        pending.extend(node.children.iter().rev().copied());
    }
    order
}
