use std::rc::Weak;

use crate::foundation::collections::FastMap;
use crate::foundation::geom::Rect;
use crate::foundation::id::NodeId;
use crate::input::Focusability;
use crate::input::sense::Sense;
use crate::tree::reconcile::{CollectionSnapshot, FocusScopeId, FocusScopeInfo, Reconciler};
use crate::tree::reference::MountedTarget;
use crate::view::{InitialFocus, RestoreFocus};

use super::Router;

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy)]
enum CollectionStep {
    Next,
    Previous,
    Spatial(Direction),
}

/// One sequential stop: an ordinary focusable node or a composite collection.
enum TabStop {
    Target(NodeId),
    Composite(CollectionSnapshot),
}

impl TabStop {
    fn target(&self) -> Option<NodeId> {
        match self {
            Self::Target(target) => Some(*target),
            Self::Composite(_) => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct CollectionFocus {
    root: NodeId,
    generation: crate::CollectionGeneration,
    target: crate::Id,
    step: CollectionStep,
}

enum CollectionAdvance {
    Focus(NodeId),
    Scroll(crate::Id),
    None,
}

#[derive(Default)]
pub(super) struct FocusScopes {
    runtime: Weak<()>,
    active: Vec<FocusScopeId>,
    last: FastMap<FocusScopeId, NodeId>,
    history: Vec<FocusHistory>,
    entered: Vec<(FocusScopeId, Option<NodeId>)>,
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
        let entered: Vec<_> = self.entered.iter().map(|(mount, _)| *mount).collect();
        self.active.retain(|mount| {
            scopes.iter().any(|scope| {
                scope.mount == *mount
                    && scope.policy.contain_focus
                    && scope.constraint_active
                    && (!scope.policy.explicit_entry || entered.contains(mount))
            })
        });
        self.last
            .retain(|mount, _| scopes.iter().any(|scope| scope.mount == *mount));
        self.entered
            .retain(|(mount, _)| scopes.iter().any(|scope| scope.mount == *mount));
        for scope in scopes.iter().filter(|scope| {
            scope.policy.contain_focus
                && scope.constraint_active
                && (!scope.policy.explicit_entry || entered.contains(&scope.mount))
        }) {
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

    fn entered(&self, mount: FocusScopeId) -> bool {
        self.entered.iter().any(|(entered, _)| *entered == mount)
    }

    /// Record the focus that crossed into each explicit-entry scope.
    ///
    /// Entries are a stack: leaving a scope drops it and everything nested
    /// deeper, while moving between siblings keeps the enclosing scope.
    fn remember_entry(
        &mut self,
        scopes: &[FocusScopeInfo<'_>],
        previous: Option<NodeId>,
        target: Option<NodeId>,
    ) {
        let inside: Vec<_> = target
            .map(|target| {
                scopes
                    .iter()
                    .filter(|scope| scope.policy.explicit_entry && scope.members.contains(&target))
                    .map(|scope| scope.mount)
                    .collect()
            })
            .unwrap_or_default();
        self.entered.retain(|(mount, _)| inside.contains(mount));
        for mount in inside {
            if !self.entered(mount) {
                self.entered.push((mount, previous));
            }
        }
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

    /// A dormant explicit-entry scope is invisible to Tab and arrow traversal.
    fn entry_allowed(&self, scopes: &[FocusScopeInfo<'_>], target: NodeId) -> bool {
        scopes.iter().all(|scope| {
            !scope.policy.explicit_entry
                || !scope.members.contains(&target)
                || self.entered(scope.mount)
        })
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
        let pending = self.resolve_pending_collection_focus(reconciler);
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
            if scope.policy.explicit_entry && !self.focus_scopes.entered(scope.mount) {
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
        if explicit.is_some() {
            self.pending_collection_focus = None;
        }
        if let Some(target) = explicit.or(pending).or(entering).or(returning) {
            if self.focused != Some(target) {
                self.keyboard_press = None;
            }
            self.focus_scopes
                .remember_entry(&scopes, self.focused, Some(target));
            self.focus_scopes.update(&scopes);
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
            self.pending_collection_focus = None;
            self.last_composite_focus = None;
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
            self.remember_composite_focus(reconciler);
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
                    if !scope.automatic_entry
                        || (scope.policy.explicit_entry && !self.focus_scopes.entered(scope.mount))
                    {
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
        self.remember_composite_focus(reconciler);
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
        self.pending_collection_focus = None;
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
        let previous = self.focused;
        self.focus_scopes.remember_entry(&scopes, previous, target);
        self.focus_scopes.update(&scopes);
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
        self.remember_composite_focus(reconciler);
        changed
    }

    /// Remember the focused key of a composite collection for its next entry.
    fn remember_composite_focus(&mut self, reconciler: &Reconciler) {
        let Some(focused) = self.focused else {
            return;
        };
        let Some((snapshot, key)) = reconciler.collection_snapshot(focused) else {
            return;
        };
        if snapshot.focus_mode == crate::CollectionFocusMode::Composite {
            self.last_composite_focus = Some((snapshot.generation, key));
        }
    }

    /// Whether Escape would leave an explicit-entry scope around the focus.
    pub(super) fn can_exit_explicit_scope(&self, reconciler: &Reconciler) -> bool {
        let Some(focused) = self.focused else {
            return false;
        };
        let scopes = reconciler.focus_scopes();
        self.focus_scopes.entered.iter().any(|(mount, _)| {
            scopes
                .iter()
                .any(|scope| scope.mount == *mount && scope.members.contains(&focused))
        })
    }

    /// Leave the innermost entered explicit scope and restore its invoker.
    pub(super) fn exit_explicit_scope(&mut self, reconciler: &Reconciler) -> bool {
        let Some(focused) = self.focused else {
            return false;
        };
        let scopes = reconciler.focus_scopes();
        let Some(position) = self.focus_scopes.entered.iter().rposition(|(mount, _)| {
            scopes
                .iter()
                .any(|scope| scope.mount == *mount && scope.members.contains(&focused))
        }) else {
            return false;
        };
        let (mount, invoker) = self.focus_scopes.entered.remove(position);
        self.focus_scopes.entered.truncate(position);
        self.focus_scopes.update(&scopes);
        let scope = scopes.iter().find(|scope| scope.mount == mount);
        let restore = invoker
            .filter(|target| {
                eligible(reconciler, *target, false) && self.focus_scopes.allows(&scopes, *target)
            })
            .or_else(|| {
                let scope = scope?;
                scope.members.iter().find_map(|member| {
                    let mut current = reconciler.node(*member)?.parent;
                    while let Some(id) = current {
                        if !scope.members.contains(&id)
                            && eligible(reconciler, id, false)
                            && self.focus_scopes.allows(&scopes, id)
                        {
                            return Some(id);
                        }
                        current = reconciler.node(id)?.parent;
                    }
                    None
                })
            });
        self.request_focus(reconciler, restore, true);
        true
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
        // A composite collection is one stop. While focus is inside it, Tab
        // leaves from the collection's position in document order.
        let composite = self
            .focused
            .and_then(|target| composite_collection(reconciler, target));
        let current = match &composite {
            Some(snapshot) => order.iter().position(|id| *id == snapshot.root),
            None => self
                .focused
                .and_then(|target| order.iter().position(|id| *id == target)),
        };
        let mut stops: Vec<(usize, TabStop)> = order
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, target)| {
                eligible(reconciler, *target, true)
                    && self.focus_scopes.allows(&scopes, *target)
                    && self.focus_scopes.entry_allowed(&scopes, *target)
                    && looping.is_none_or(|scope| scope.members.contains(target))
                    && !is_composite_member(reconciler, *target)
            })
            .map(|(position, target)| (position, TabStop::Target(target)))
            .collect();
        for (position, root) in order.iter().copied().enumerate() {
            let Some(snapshot) = reconciler.collection_snapshot_root(root) else {
                continue;
            };
            if snapshot.focus_mode == crate::CollectionFocusMode::Composite
                && self.focus_scopes.allows(&scopes, root)
                && self.focus_scopes.entry_allowed(&scopes, root)
                && looping.is_none_or(|scope| scope.members.contains(&root))
            {
                stops.push((position, TabStop::Composite(snapshot)));
            }
        }
        stops.sort_by_key(|(position, _)| *position);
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
        let next_target = next.and_then(|(_, stop)| stop.target());
        if composite.is_none()
            && let Some(focused) = self.focused
            && let Some((snapshot, key)) = reconciler.collection_snapshot(focused)
            && snapshot.focus_mode == crate::CollectionFocusMode::Sequence
        {
            let stays =
                next_target.is_some_and(|target| reconciler.element_within(target, snapshot.root));
            if !stays {
                let step = if forward {
                    CollectionStep::Next
                } else {
                    CollectionStep::Previous
                };
                match self.collection_advance(reconciler, &scopes, &snapshot, key, step) {
                    CollectionAdvance::Focus(target) => {
                        return self.request_focus(reconciler, Some(target), true);
                    }
                    CollectionAdvance::Scroll(target) => {
                        return self.request_collection_key(reconciler, &snapshot, target, step);
                    }
                    CollectionAdvance::None => {}
                }
            }
        }
        let wraps = looping.is_some() || self.focus_scopes.active.is_empty();
        let next = next.or_else(|| {
            wraps
                .then(|| if forward { stops.first() } else { stops.last() })
                .flatten()
        });
        let Some((_, stop)) = next else {
            return false;
        };
        match stop {
            TabStop::Target(target) => self.request_focus(reconciler, Some(*target), true),
            TabStop::Composite(snapshot) => {
                self.enter_composite(reconciler, &scopes, snapshot, forward)
            }
        }
    }

    /// Enter a composite collection at its last focused item, then its first.
    fn enter_composite(
        &mut self,
        reconciler: &Reconciler,
        scopes: &[FocusScopeInfo<'_>],
        snapshot: &CollectionSnapshot,
        forward: bool,
    ) -> bool {
        let step = if forward {
            CollectionStep::Next
        } else {
            CollectionStep::Previous
        };
        if let Some((generation, key)) = &self.last_composite_focus
            && *generation == snapshot.generation
        {
            if let Some(slot) = reconciler.collection_slot(snapshot.root, *key) {
                if let Some(target) =
                    self.focusable_within(reconciler, scopes, slot, forward, false)
                {
                    return self.request_focus(reconciler, Some(target), true);
                }
            } else if snapshot.rect(*key).is_some() {
                return self.request_collection_key(reconciler, snapshot, *key, step);
            }
        }
        if let Some(target) = document_order(reconciler).into_iter().find(|target| {
            reconciler.element_within(*target, snapshot.root)
                && eligible(reconciler, *target, false)
                && self.focus_scopes.allows(scopes, *target)
        }) {
            return self.request_focus(reconciler, Some(target), true);
        }
        let Some(first) = snapshot.key(0) else {
            return false;
        };
        let Some(count) = snapshot.position(first).map(|position| position.count) else {
            return false;
        };
        let Some(last_index) = count.checked_sub(1) else {
            return false;
        };
        let Some(key) = (if forward {
            Some(first)
        } else {
            snapshot.key(last_index)
        }) else {
            return false;
        };
        if snapshot.rect(key).is_none() {
            return false;
        }
        self.request_collection_key(reconciler, snapshot, key, step)
    }

    /// Move focus to the nearest stop in a visual direction.
    pub(super) fn focus_spatial(&mut self, reconciler: &Reconciler, direction: Direction) -> bool {
        self.focus_visible = true;
        let scopes = reconciler.focus_scopes();
        let bounds = self
            .focused
            .and_then(|focused| scroll_bounds(reconciler, focused));
        let items: Vec<_> = document_order(reconciler)
            .into_iter()
            .filter(|target| {
                eligible(reconciler, *target, false)
                    && self.focus_scopes.allows(&scopes, *target)
                    && self.focus_scopes.entry_allowed(&scopes, *target)
                    && bounds.is_none_or(|root| reconciler.element_within(*target, root))
            })
            .filter_map(|target| {
                let rect = reconciler.node(target)?.element.state.visual_rect();
                (!rect.is_empty()).then_some((target, rect))
            })
            .collect();
        let Some((current, from)) = self
            .focused
            .and_then(|focused| items.iter().find(|(target, _)| *target == focused).copied())
        else {
            let Some((first, _)) = items.first() else {
                return false;
            };
            return self.request_focus(reconciler, Some(*first), true);
        };
        if let Some((snapshot, key)) = reconciler.collection_snapshot(current) {
            let inside = items
                .iter()
                .filter(|(target, _)| {
                    *target != current && reconciler.element_within(*target, snapshot.root)
                })
                .filter_map(|(target, rect)| {
                    spatial_score(from, *rect, direction).map(|score| (score, *target))
                })
                .min_by(|left, right| {
                    left.0
                        .0
                        .total_cmp(&right.0.0)
                        .then(left.0.1.total_cmp(&right.0.1))
                        .then(left.0.2.total_cmp(&right.0.2))
                });
            if let Some((_, target)) = inside {
                return self.request_focus(reconciler, Some(target), true);
            }
            match self.collection_advance(
                reconciler,
                &scopes,
                &snapshot,
                key,
                CollectionStep::Spatial(direction),
            ) {
                CollectionAdvance::Focus(target) => {
                    return self.request_focus(reconciler, Some(target), true);
                }
                CollectionAdvance::Scroll(target) => {
                    return self.request_collection_key(
                        reconciler,
                        &snapshot,
                        target,
                        CollectionStep::Spatial(direction),
                    );
                }
                CollectionAdvance::None => {}
            }
        }
        let best = items
            .iter()
            .filter(|(target, _)| *target != current)
            .filter_map(|(target, rect)| {
                spatial_score(from, *rect, direction).map(|score| (score, *target))
            })
            .min_by(|left, right| {
                left.0
                    .0
                    .total_cmp(&right.0.0)
                    .then(left.0.1.total_cmp(&right.0.1))
                    .then(left.0.2.total_cmp(&right.0.2))
            });
        best.is_some_and(|(_, target)| self.request_focus(reconciler, Some(target), true))
    }

    fn collection_advance(
        &self,
        reconciler: &Reconciler,
        scopes: &[FocusScopeInfo<'_>],
        snapshot: &CollectionSnapshot,
        from: crate::Id,
        step: CollectionStep,
    ) -> CollectionAdvance {
        let Some(position) = snapshot.position(from) else {
            return CollectionAdvance::None;
        };
        match step {
            CollectionStep::Next | CollectionStep::Previous => {
                let forward = matches!(step, CollectionStep::Next);
                let mut index = position.index as isize + if forward { 1 } else { -1 };
                while index >= 0 && (index as usize) < position.count {
                    let Some(key) = snapshot.key(index as usize) else {
                        break;
                    };
                    if let Some(slot) = reconciler.collection_slot(snapshot.root, key) {
                        if let Some(target) =
                            self.focusable_within(reconciler, scopes, slot, forward, true)
                        {
                            return CollectionAdvance::Focus(target);
                        }
                    } else if snapshot.rect(key).is_some() {
                        return CollectionAdvance::Scroll(key);
                    }
                    index += if forward { 1 } else { -1 };
                }
                CollectionAdvance::None
            }
            CollectionStep::Spatial(direction) => {
                let Some(from_rect) = snapshot.visual_rect(from) else {
                    return CollectionAdvance::None;
                };
                let mut candidates = Vec::new();
                for index in 0..position.count {
                    let Some(key) = snapshot.key(index) else {
                        continue;
                    };
                    if key == from {
                        continue;
                    }
                    let Some(rect) = snapshot.visual_rect(key) else {
                        continue;
                    };
                    if let Some(score) = spatial_score(from_rect, rect, direction) {
                        candidates.push((score, index, key));
                    }
                }
                candidates.sort_by(|left, right| {
                    left.0
                        .0
                        .total_cmp(&right.0.0)
                        .then(left.0.1.total_cmp(&right.0.1))
                        .then(left.0.2.total_cmp(&right.0.2))
                        .then(left.1.cmp(&right.1))
                });
                for (_, _, key) in candidates {
                    if let Some(slot) = reconciler.collection_slot(snapshot.root, key) {
                        if let Some(target) =
                            self.focusable_within(reconciler, scopes, slot, true, false)
                        {
                            return CollectionAdvance::Focus(target);
                        }
                    } else {
                        return CollectionAdvance::Scroll(key);
                    }
                }
                CollectionAdvance::None
            }
        }
    }

    fn focusable_within(
        &self,
        reconciler: &Reconciler,
        scopes: &[FocusScopeInfo<'_>],
        root: NodeId,
        forward: bool,
        sequential: bool,
    ) -> Option<NodeId> {
        let mut candidates: Vec<_> = document_order(reconciler)
            .into_iter()
            .filter(|target| {
                reconciler.element_within(*target, root)
                    && eligible(reconciler, *target, sequential)
                    && self.focus_scopes.allows(scopes, *target)
            })
            .collect();
        if !forward {
            candidates.reverse();
        }
        candidates.into_iter().next()
    }

    fn request_collection_key(
        &mut self,
        reconciler: &Reconciler,
        snapshot: &CollectionSnapshot,
        target: crate::Id,
        step: CollectionStep,
    ) -> bool {
        if snapshot.rect(target).is_none() {
            return false;
        }
        reconciler.scroll_node_to_key(
            snapshot.root,
            snapshot.generation.clone(),
            target,
            crate::input::scroll::ScrollAlignment::Nearest,
            crate::input::scroll::ScrollBehavior::Instant,
        );
        self.pending_collection_focus = Some(CollectionFocus {
            root: snapshot.root,
            generation: snapshot.generation.clone(),
            target,
            step,
        });
        true
    }

    fn resolve_pending_collection_focus(&mut self, reconciler: &Reconciler) -> Option<NodeId> {
        let pending = self.pending_collection_focus.take()?;
        let snapshot = reconciler.collection_snapshot_root(pending.root)?;
        if snapshot.generation != pending.generation {
            return None;
        }
        let scopes = reconciler.focus_scopes();
        if let Some(slot) = reconciler.collection_slot(pending.root, pending.target) {
            let forward = !matches!(pending.step, CollectionStep::Previous);
            let sequential = !matches!(pending.step, CollectionStep::Spatial(_));
            if let Some(target) =
                self.focusable_within(reconciler, &scopes, slot, forward, sequential)
            {
                return Some(target);
            }
        } else if snapshot.rect(pending.target).is_some() {
            reconciler.scroll_node_to_key(
                pending.root,
                pending.generation.clone(),
                pending.target,
                crate::input::scroll::ScrollAlignment::Nearest,
                crate::input::scroll::ScrollBehavior::Instant,
            );
            self.pending_collection_focus = Some(pending);
            return None;
        } else {
            return None;
        }
        match self.collection_advance(reconciler, &scopes, &snapshot, pending.target, pending.step)
        {
            CollectionAdvance::Focus(target) => Some(target),
            CollectionAdvance::Scroll(target) => {
                reconciler.scroll_node_to_key(
                    pending.root,
                    pending.generation.clone(),
                    target,
                    crate::input::scroll::ScrollAlignment::Nearest,
                    crate::input::scroll::ScrollBehavior::Instant,
                );
                self.pending_collection_focus = Some(CollectionFocus { target, ..pending });
                None
            }
            CollectionAdvance::None => None,
        }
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

/// How well `to` sits in `direction` from `from`, as (band miss, gap, misalignment).
///
/// Lexicographic order keeps a candidate in the current visual band when one exists,
/// then prefers the smallest gap, then the closest alignment.
fn spatial_score(from: Rect, to: Rect, direction: Direction) -> Option<(f32, f32, f32)> {
    let (a, b) = (from.center(), to.center());
    let (gap, misalign, band) = match direction {
        Direction::Right => (
            to.min_x() - from.max_x(),
            (b.y - a.y).abs(),
            to.min_y() < from.max_y() && to.max_y() > from.min_y(),
        ),
        Direction::Left => (
            from.min_x() - to.max_x(),
            (b.y - a.y).abs(),
            to.min_y() < from.max_y() && to.max_y() > from.min_y(),
        ),
        Direction::Down => (
            to.min_y() - from.max_y(),
            (b.x - a.x).abs(),
            to.min_x() < from.max_x() && to.max_x() > from.min_x(),
        ),
        Direction::Up => (
            from.min_y() - to.max_y(),
            (b.x - a.x).abs(),
            to.min_x() < from.max_x() && to.max_x() > from.min_x(),
        ),
    };
    let beyond = match direction {
        Direction::Right => b.x > a.x,
        Direction::Left => b.x < a.x,
        Direction::Down => b.y > a.y,
        Direction::Up => b.y < a.y,
    };
    if gap < 0.0 && !beyond {
        return None;
    }
    Some((if band { 0.0 } else { 1.0 }, gap.max(0.0), misalign))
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

/// The nearest engine-owned scroller above `from`; an app-owned one ends the chain.
fn scroll_bounds(reconciler: &Reconciler, from: NodeId) -> Option<NodeId> {
    let mut current = Some(from);
    while let Some(id) = current {
        let node = reconciler.node(id)?;
        let sense = node.sense();
        if sense.contains(Sense::SCROLL_OWNED) {
            return Some(id);
        }
        if sense.contains(Sense::SCROLL) {
            return None;
        }
        current = node.parent;
    }
    None
}

/// The composite collection containing `node`, if its nearest collection is one.
fn composite_collection(reconciler: &Reconciler, node: NodeId) -> Option<CollectionSnapshot> {
    let (snapshot, _) = reconciler.collection_snapshot(node)?;
    (snapshot.focus_mode == crate::CollectionFocusMode::Composite).then_some(snapshot)
}

/// Whether `node` belongs to a composite collection and is not its own tab stop.
fn is_composite_member(reconciler: &Reconciler, node: NodeId) -> bool {
    composite_collection(reconciler, node).is_some()
        || reconciler
            .collection_snapshot_root(node)
            .is_some_and(|snapshot| snapshot.focus_mode == crate::CollectionFocusMode::Composite)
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
