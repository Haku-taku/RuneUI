use crate::foundation::collections::{FastMap, FastSet};
use crate::foundation::geom::{Point, Rect, Size};
use crate::foundation::id::{Id, NodeId};
use crate::layout::{OverlayPlacement, PlatformPanel, Presentation};
use crate::tree::output::RegionId;
use crate::tree::reference::MountedTarget;
use crate::view::{PopupAnchor, PopupDismissReason};

use super::Reconciler;

pub(super) struct PopupActivation {
    pub region: RegionId,
    pub root: NodeId,
    pub anchor: PopupAnchor,
    pub captured: Option<MountedTarget>,
    pub available: bool,
    pub notified: bool,
    pub order: u64,
    pub configured: Option<Rect>,
    pub layout_key: Option<PopupLayoutKey>,
    measurement: Option<PopupMeasurement>,
    placement: Option<PopupPlacement>,
}

struct PopupPlacement {
    revision: std::rc::Rc<()>,
    available: Size,
    layout: crate::layout::taffy::DetachedLayout,
}

struct PopupMeasurement {
    revision: std::rc::Rc<()>,
    viewport: Rect,
    available: Size,
    size: Size,
}

#[derive(PartialEq)]
pub(super) struct PopupLayoutKey {
    anchor: Rect,
    size: Size,
    bounds: Option<Rect>,
    side: crate::layout::Side,
    align: crate::layout::OverlayAlign,
    gap: f32,
    fit: crate::layout::Fit,
    presentation: Presentation,
    constrained: bool,
}

pub(super) struct PromotedRoot {
    pub order: u64,
    pub available: bool,
}

fn anchor_side_bounds(anchor: Rect, bounds: Rect, side: crate::layout::Side, gap: f32) -> Rect {
    use crate::layout::Side;
    match side {
        Side::Below => {
            let top = (anchor.max_y() + gap).clamp(bounds.min_y(), bounds.max_y());
            Rect::new(bounds.min_x(), top, bounds.size.w, bounds.max_y() - top)
        }
        Side::Above => {
            let bottom = (anchor.min_y() - gap).clamp(bounds.min_y(), bounds.max_y());
            Rect::new(
                bounds.min_x(),
                bounds.min_y(),
                bounds.size.w,
                bottom - bounds.min_y(),
            )
        }
        Side::Right => {
            let left = (anchor.max_x() + gap).clamp(bounds.min_x(), bounds.max_x());
            Rect::new(left, bounds.min_y(), bounds.max_x() - left, bounds.size.h)
        }
        Side::Left => {
            let right = (anchor.min_x() - gap).clamp(bounds.min_x(), bounds.max_x());
            Rect::new(
                bounds.min_x(),
                bounds.min_y(),
                right - bounds.min_x(),
                bounds.size.h,
            )
        }
    }
}

impl Reconciler {
    /// Apply compositor geometry before drawing or routing panel input.
    #[doc(hidden)]
    pub fn configure_popup(&mut self, root: NodeId, rectangle: Rect) -> bool {
        if !rectangle.origin.x.is_finite()
            || !rectangle.origin.y.is_finite()
            || !rectangle.size.w.is_finite()
            || !rectangle.size.h.is_finite()
            || rectangle.size.w <= 0.0
            || rectangle.size.h <= 0.0
        {
            return false;
        }
        let Some(popup) = self.popups.values_mut().find(|popup| popup.root == root) else {
            return false;
        };
        if popup.configured == Some(rectangle) {
            return false;
        }
        popup.configured = Some(rectangle);
        self.invalidate_layout();
        true
    }

    pub(super) fn commit_popups(&mut self) {
        let mut declarations: Vec<_> = self
            .scopes
            .values()
            .filter_map(|scope| {
                scope
                    .popup
                    .as_ref()
                    .map(|popup| (scope.path, scope.output, popup.anchor.clone()))
            })
            .collect();
        declarations.sort_by_key(|(path, _, _)| self.popup_position(*path));
        let live: FastSet<_> = declarations.iter().map(|(path, _, _)| *path).collect();
        self.popups.retain(|path, _| live.contains(path));
        let mut renewed = FastSet::default();
        for (path, region, anchor) in declarations {
            let Some(root) = self.regions.root(region) else {
                continue;
            };
            let mut parent = self.popup_parent(path);
            let mut renewed_parent = false;
            while let Some(ancestor) = parent {
                if renewed.contains(&ancestor) {
                    renewed_parent = true;
                    break;
                }
                parent = self.popup_parent(ancestor);
            }
            if !renewed_parent
                && self.popups.get(&path).is_some_and(|previous| {
                    previous.region == region
                        && previous.root == root
                        && previous.anchor.same_descriptor(&anchor)
                })
            {
                continue;
            }
            renewed.insert(path);
            let captured = match &anchor {
                PopupAnchor::Element(reference) => match self.capture_target(reference) {
                    Ok(target) => Some(target),
                    Err(error) => {
                        log::warn!("popup anchor: {error}");
                        None
                    }
                },
                PopupAnchor::Point(_) | PopupAnchor::Viewport(_) => None,
            };
            let available = match &anchor {
                PopupAnchor::Element(_) => captured.as_ref().is_some_and(|target| {
                    self.resolve_target(target)
                        .is_ok_and(|anchor| !self.element_within(anchor, root))
                }),
                PopupAnchor::Point(point) => point.x.is_finite() && point.y.is_finite(),
                PopupAnchor::Viewport(_) => true,
            };
            let order = self.next_promotion;
            self.next_promotion += 1;
            self.promoted
                .insert(root, PromotedRoot { order, available });
            self.popups.insert(
                path,
                PopupActivation {
                    region,
                    root,
                    anchor,
                    captured,
                    available,
                    notified: false,
                    order,
                    configured: None,
                    layout_key: None,
                    measurement: None,
                    placement: None,
                },
            );
        }
        let dependencies: FastMap<_, _> = self
            .popups
            .iter()
            .filter_map(|(path, popup)| {
                let mut current = Some(self.resolve_target(popup.captured.as_ref()?).ok()?);
                while let Some(target) = current {
                    if let Some((other, _)) = self
                        .popups
                        .iter()
                        .find(|(_, candidate)| candidate.root == target)
                    {
                        return Some((*path, *other));
                    }
                    current = self.node(target)?.parent;
                }
                None
            })
            .collect();
        let cycles: Vec<_> = dependencies
            .keys()
            .copied()
            .filter(|start| {
                let mut visited = FastSet::default();
                let mut current = Some(*start);
                while let Some(path) = current {
                    if !visited.insert(path) {
                        return true;
                    }
                    current = dependencies.get(&path).copied();
                }
                false
            })
            .collect();
        for path in cycles {
            if let Some(popup) = self.popups.get_mut(&path) {
                if popup.available {
                    log::warn!("popup anchor dependency cycle");
                }
                popup.available = false;
            }
        }
        let invalid: Vec<_> = self
            .popups
            .iter()
            .filter_map(|(path, popup)| {
                let valid = popup.available
                    && match &popup.anchor {
                        PopupAnchor::Element(_) => popup.captured.as_ref().is_some_and(|target| {
                            self.resolve_target(target)
                                .is_ok_and(|anchor| !self.element_within(anchor, popup.root))
                        }),
                        PopupAnchor::Point(_) | PopupAnchor::Viewport(_) => true,
                    };
                (!valid).then_some(*path)
            })
            .collect();
        for path in invalid {
            if let Some(popup) = self.popups.get_mut(&path) {
                if popup.available {
                    log::warn!("popup anchor mount is unavailable");
                }
                popup.available = false;
            }
        }
        let paths: Vec<_> = self.popups.keys().copied().collect();
        let parents: FastMap<_, _> = paths
            .iter()
            .filter_map(|path| self.popup_parent(*path).map(|parent| (*path, parent)))
            .collect();
        for path in paths {
            let mut parent = parents.get(&path).copied();
            let mut invalid_parent = false;
            while let Some(ancestor) = parent {
                if self
                    .popups
                    .get(&ancestor)
                    .is_some_and(|popup| !popup.available)
                {
                    invalid_parent = true;
                    break;
                }
                parent = parents.get(&ancestor).copied();
            }
            if invalid_parent && let Some(popup) = self.popups.get_mut(&path) {
                popup.available = false;
                popup.notified = true;
            }
        }
        for popup in self.popups.values() {
            if let Some(root) = self.promoted.get_mut(&popup.root) {
                root.available = popup.available;
            }
        }
        for path in self.scopes.keys() {
            let mut current = Some(*path);
            let mut suppressed = false;
            while let Some(scope) = current.and_then(|path| self.scopes.get(&path)) {
                if self
                    .popups
                    .get(&scope.path)
                    .is_some_and(|popup| !popup.available)
                {
                    suppressed = true;
                    break;
                }
                current = Some(scope.parent);
            }
            self.task_mounts.suppress(*path, suppressed);
        }
        self.refresh_focus_members();
    }

    fn popup_position(&self, path: Id) -> Vec<u32> {
        let mut position = Vec::new();
        let mut current = Some(path);
        while let Some(scope) = current.and_then(|path| self.scopes.get(&path)) {
            position.push(scope.position);
            current = Some(scope.parent);
        }
        position.reverse();
        position
    }

    fn popup_parent(&self, path: Id) -> Option<Id> {
        let mut current = self.scopes.get(&path)?.parent;
        while let Some(scope) = self.scopes.get(&current) {
            if scope.popup.is_some() {
                return Some(scope.path);
            }
            current = scope.parent;
        }
        None
    }

    pub(crate) fn element_within(&self, element: NodeId, root: NodeId) -> bool {
        let mut current = Some(element);
        while let Some(node) = current.and_then(|id| self.node(id)) {
            if node.id == root {
                return true;
            }
            current = node.parent;
        }
        false
    }

    pub(super) fn scope_within_popup(&self, path: Id, root: NodeId) -> bool {
        let mut current = Some(path);
        while let Some(scope) = current.and_then(|path| self.scopes.get(&path)) {
            if self
                .popups
                .get(&scope.path)
                .is_some_and(|popup| popup.root == root)
            {
                return true;
            }
            current = Some(scope.parent);
        }
        false
    }

    pub(crate) fn modal_root(&self) -> Option<NodeId> {
        self.popups
            .iter()
            .filter(|(path, popup)| {
                popup.available
                    && self.popup_allows(popup.root)
                    && self.popup_accepts_input(popup.root)
                    && self
                        .scopes
                        .get(path)
                        .and_then(|scope| scope.popup.as_ref())
                        .is_some_and(|popup| popup.policy.modal && popup.policy.interactive)
            })
            .max_by_key(|(_, popup)| popup.order)
            .map(|(_, popup)| popup.root)
    }

    #[doc(hidden)]
    pub fn modal_input_area(&self) -> Option<Rect> {
        Some(self.node(self.modal_root()?)?.element.state.clip.viewport)
    }

    #[doc(hidden)]
    pub fn input_allows(&self, element: NodeId) -> bool {
        self.popup_allows(element)
            && self.popup_accepts_input(element)
            && self
                .modal_root()
                .is_none_or(|root| self.element_within(element, root))
    }

    fn popup_accepts_input(&self, element: NodeId) -> bool {
        !self.popups.iter().any(|(path, popup)| {
            self.element_within(element, popup.root)
                && self
                    .scopes
                    .get(path)
                    .and_then(|scope| scope.popup.as_ref())
                    .is_some_and(|declaration| !declaration.policy.interactive)
        })
    }

    pub(crate) fn accepts_application_command(
        &self,
        owner: NodeId,
        command: crate::input::shortcut::ShortcutId,
    ) -> bool {
        if !self.popup_allows(owner) || !self.popup_accepts_input(owner) {
            return false;
        }
        let mut current = Some(owner);
        while let Some(id) = current {
            let Some(node) = self.node(id) else {
                return false;
            };
            if node.held || node.is_disabled() || node.element.paint.hidden {
                return false;
            }
            current = node.parent;
        }
        let Some(active) = self.modal_root() else {
            return true;
        };
        self.popups.iter().all(|(path, popup)| {
            if !popup.available
                || !self.element_within(active, popup.root)
                || self.element_within(owner, popup.root)
            {
                return true;
            }
            self.scopes
                .get(path)
                .and_then(|scope| scope.popup.as_ref())
                .is_none_or(|declaration| {
                    !declaration.policy.modal
                        || !declaration.policy.interactive
                        || declaration
                            .policy
                            .allowed_application_commands
                            .contains(&command)
                })
        })
    }

    pub(crate) fn popup_allows(&self, element: NodeId) -> bool {
        if self
            .promoted
            .iter()
            .any(|(root, promoted)| !promoted.available && self.element_within(element, *root))
        {
            return false;
        }
        !self.popups.values().any(|popup| {
            if !self.element_within(element, popup.root) {
                return false;
            }
            if !popup.available {
                return true;
            }
            let mut current = Some(popup.root);
            while let Some(node) = current.and_then(|id| self.node(id)) {
                if node.held || node.element.paint.hidden || node.element.interaction.disabled {
                    return true;
                }
                current = node.parent;
            }
            false
        })
    }

    /// The highest active popup that can still take input.
    ///
    /// One input event targets at most this popup. A disabled policy on it does not fall
    /// through to a lower popup, because the lower one is not what the user is seeing.
    fn top_popup_path(&self) -> Option<Id> {
        self.popups
            .iter()
            .filter(|(path, popup)| {
                popup.available
                    && self.popup_allows(popup.root)
                    && self
                        .scopes
                        .get(path)
                        .and_then(|scope| scope.popup.as_ref())
                        .is_some()
            })
            .max_by_key(|(_, popup)| popup.order)
            .map(|(path, _)| *path)
    }

    pub(crate) fn top_input_popup_root(&self) -> Option<NodeId> {
        self.popups
            .get(&self.top_popup_path()?)
            .map(|popup| popup.root)
    }

    pub(super) fn top_interactive_popup_root(&self) -> Option<NodeId> {
        self.popups
            .values()
            .filter(|popup| popup.available && self.accepts_input(popup.root))
            .max_by_key(|popup| popup.order)
            .map(|popup| popup.root)
    }

    pub(crate) fn input_menu(&self) -> Option<(NodeId, crate::view::MenuNavigation)> {
        let root = self.top_interactive_popup_root()?;
        let (path, popup) = self.popups.iter().find(|(_, popup)| popup.root == root)?;
        let navigation = self
            .scopes
            .get(path)?
            .popup
            .as_ref()?
            .policy
            .menu_navigation?;
        Some((popup.root, navigation))
    }

    pub(crate) fn popup_retains_pointer_focus(&self, hit: NodeId) -> bool {
        self.popups
            .iter()
            .filter(|(_, popup)| {
                popup.available
                    && self.accepts_input(popup.root)
                    && self.element_within(hit, popup.root)
            })
            .max_by_key(|(_, popup)| popup.order)
            .and_then(|(path, _)| self.scopes.get(path)?.popup.as_ref())
            .is_some_and(|popup| popup.policy.retain_pointer_focus)
    }

    pub(crate) fn dismiss_menu_chain_on_tab(&self, root: NodeId) -> NodeId {
        let mut menus: Vec<_> = self
            .popups
            .iter()
            .filter(|(_, popup)| self.element_within(root, popup.root))
            .filter_map(|(path, popup)| {
                let declaration = self.scopes.get(path)?.popup.as_ref()?;
                declaration.policy.menu_navigation?;
                Some((popup.order, popup.root, declaration.on_dismiss.clone()))
            })
            .collect();
        menus.sort_by_key(|(order, _, _)| std::cmp::Reverse(*order));
        let outer = menus.last().map_or(root, |(_, root, _)| *root);
        for (_, _, callback) in menus {
            if let Some(callback) = callback {
                callback.emit(PopupDismissReason::Tab);
            }
        }
        outer
    }

    pub(crate) fn close_menu_level(&self, root: NodeId) {
        let has_parent = self.popups.iter().any(|(path, popup)| {
            popup.root != root
                && self.element_within(root, popup.root)
                && self
                    .scopes
                    .get(path)
                    .and_then(|scope| scope.popup.as_ref())
                    .is_some_and(|declaration| declaration.policy.menu_navigation.is_some())
        });
        if !has_parent {
            return;
        }
        if let Some(declaration) = self
            .popups
            .iter()
            .find(|(_, popup)| popup.root == root)
            .and_then(|(path, _)| self.scopes.get(path)?.popup.as_ref())
            && declaration.policy.dismiss_on_escape
            && let Some(callback) = declaration.on_dismiss.clone()
        {
            callback.emit(PopupDismissReason::Escape);
        }
    }

    /// The highest active popup handles an unhandled Escape.
    ///
    /// A disabled dismissal policy still consumes the key so it cannot fall through to a
    /// lower popup or a window command. The callback is an intent: the author
    /// clears its own open state.
    pub(crate) fn dismiss_top_popup_on_escape(&self) -> bool {
        let Some(path) = self.top_popup_path() else {
            return false;
        };
        if let Some(popup) = self
            .scopes
            .get(&path)
            .and_then(|scope| scope.popup.as_ref())
            && popup.policy.dismiss_on_escape
            && let Some(callback) = popup.on_dismiss.clone()
        {
            callback.emit(PopupDismissReason::Escape);
        }
        true
    }

    /// A primary press outside the highest popup asks it to close.
    ///
    /// The press is consumed so it cannot also activate the control underneath: the user
    /// aimed at dismissing the panel, not at what it covered. A disabled policy leaves the
    /// press to ordinary routing, so a persistent popup does not swallow background input.
    /// `hit` is the node the press landed on, or `None` for inert ground.
    pub(crate) fn dismiss_top_popup_on_outside_press(&self, hit: Option<NodeId>) -> bool {
        let Some(mut path) = self.top_popup_path() else {
            return false;
        };
        if self
            .scopes
            .get(&path)
            .and_then(|scope| scope.popup.as_ref())
            .is_some_and(|popup| popup.policy.menu_navigation.is_some())
        {
            while let Some(parent) = self.popup_parent(path) {
                if !self
                    .scopes
                    .get(&parent)
                    .and_then(|scope| scope.popup.as_ref())
                    .is_some_and(|popup| popup.policy.menu_navigation.is_some())
                {
                    break;
                }
                path = parent;
            }
        }
        let Some(popup) = self.popups.get(&path) else {
            return false;
        };
        if hit.is_some_and(|target| self.element_within(target, popup.root)) {
            return false;
        }
        let Some(declaration) = self
            .scopes
            .get(&path)
            .and_then(|scope| scope.popup.as_ref())
        else {
            return false;
        };
        if !declaration.policy.dismiss_on_outside_press {
            return false;
        }
        // A stale anchor cannot exempt a press from dismissal.
        if !declaration.policy.dismiss_on_anchor_press
            && let Some(anchor) = popup
                .captured
                .as_ref()
                .and_then(|anchor| self.resolve_target(anchor).ok())
            && hit.is_some_and(|target| self.element_within(target, anchor))
        {
            return false;
        }
        if let Some(callback) = declaration.on_dismiss.clone() {
            callback.emit(PopupDismissReason::OutsidePress);
        }
        true
    }

    #[doc(hidden)]
    pub fn dismiss_popup_surface(&mut self, root: NodeId) -> bool {
        let Some((path, popup)) = self
            .popups
            .iter_mut()
            .find(|(_, popup)| popup.root == root && popup.available)
        else {
            return false;
        };
        let callback = self
            .scopes
            .get(path)
            .and_then(|scope| scope.popup.as_ref())
            .and_then(|popup| popup.on_dismiss.clone());
        popup.notified = true;
        if let Some(callback) = callback {
            callback.emit(PopupDismissReason::OutsidePress);
            true
        } else {
            false
        }
    }

    pub(crate) fn is_promoted(&self, element: NodeId) -> bool {
        self.promoted.contains_key(&element)
    }

    #[doc(hidden)]
    pub fn visual_parent(&self, element: NodeId) -> Option<NodeId> {
        (!self.is_promoted(element))
            .then(|| self.node(element)?.parent)
            .flatten()
    }

    pub(crate) fn promoted_roots(&self) -> Vec<NodeId> {
        let mut roots: Vec<_> = self
            .promoted
            .iter()
            .map(|(root, promoted)| (promoted.order, *root))
            .collect();
        roots.sort_by_key(|(order, _)| *order);
        roots.into_iter().map(|(_, root)| root).collect()
    }

    pub(crate) fn layout_popups<M: crate::layout::engine::TextMeasure>(
        &mut self,
        engine: &mut crate::layout::taffy::TaffyLayout<M>,
        viewport: Rect,
    ) {
        use crate::layout::geometry::{accumulate_offsets, compute_masks};
        use crate::layout::taffy::DetachedLayout;

        let mut pending: Vec<_> = self
            .popups
            .iter()
            .filter(|(_, popup)| popup.available)
            .map(|(path, popup)| (popup.order, *path))
            .collect();
        pending.sort_by_key(|(order, _)| *order);
        let mut settled = FastSet::default();
        while !pending.is_empty() {
            let next = pending.iter().position(|(_, path)| {
                let Some(popup) = self.popups.get(path) else {
                    return true;
                };
                let anchor = popup
                    .captured
                    .as_ref()
                    .and_then(|target| self.resolve_target(target).ok());
                let dependencies = self.popups.iter().filter(|(other, candidate)| {
                    *other != path
                        && candidate.available
                        && (self.scope_within(*path, **other)
                            || anchor
                                .is_some_and(|anchor| self.element_within(anchor, candidate.root)))
                });
                dependencies
                    .into_iter()
                    .all(|(other, _)| settled.contains(other))
            });
            let Some(index) = next else {
                log::warn!("popup layout dependency cycle");
                for (_, path) in pending.drain(..) {
                    if let Some(popup) = self.popups.get_mut(&path) {
                        popup.available = false;
                    }
                }
                self.commit_popups();
                break;
            };
            let (_, path) = pending.remove(index);
            settled.insert(path);
            let Some(popup) = self.popups.get(&path) else {
                continue;
            };
            let root = popup.root;
            let viewport_anchor = match &popup.anchor {
                PopupAnchor::Viewport(anchor) => Some(*anchor),
                _ => None,
            };
            let anchor = match &popup.anchor {
                PopupAnchor::Point(point) => Some(Rect::from_origin_size(*point, Size::ZERO)),
                PopupAnchor::Viewport(_) => Some(viewport),
                PopupAnchor::Element(_) => popup
                    .captured
                    .as_ref()
                    .and_then(|target| self.resolve_target(target).ok())
                    .filter(|target| self.anchor_has_geometry(*target))
                    .and_then(|target| {
                        crate::render::transform::template_unclipped_bounds(self, target)
                    }),
            };
            let policy = self
                .scopes
                .get(&path)
                .and_then(|scope| scope.popup.as_ref())
                .map(|popup| popup.policy.clone());
            let Some((anchor, policy)) = anchor
                .zip(policy)
                .filter(|(_, policy)| policy.gap.is_finite() && policy.gap >= 0.0)
            else {
                if let Some(popup) = self.popups.get_mut(&path) {
                    popup.available = false;
                }
                self.commit_popups();
                continue;
            };
            if !self.popup_allows(root) {
                continue;
            }
            let presentation =
                crate::layout::preferred_presentation(self, root, policy.presentation);
            let parent_viewport = crate::layout::panel_host(self, root)
                .and_then(|parent| {
                    self.platform_panels
                        .iter()
                        .find(|panel| panel.node == parent)
                })
                .map_or(viewport, |panel| panel.rect);
            let in_parent = presentation == Presentation::Parent
                || self.panel_presentation.get(&root) == Some(&false);
            let bounds = if in_parent {
                Some(parent_viewport)
            } else {
                self.output_bounds
            };
            let available = if in_parent || policy.constrain_to_bounds {
                bounds.map_or(Size::new(f32::INFINITY, f32::INFINITY), |bounds| {
                    bounds.size
                })
            } else {
                Size::new(f32::INFINITY, f32::INFINITY)
            };
            let mut pending = vec![root];
            let mut dirty = false;
            while let Some(id) = pending.pop() {
                if let Some(node) = self.node(id) {
                    dirty |= node.element.state.layout.dirty;
                    if !matches!(
                        node.element.virtual_layout,
                        Some(crate::view::lazy::VirtualLayout::Extent(_))
                    ) {
                        pending.extend(node.children.iter().copied());
                    }
                }
            }
            let retained = self.popups.get(&path).and_then(|popup| {
                popup
                    .measurement
                    .as_ref()
                    .filter(|measurement| {
                        !dirty
                            && std::rc::Rc::ptr_eq(&measurement.revision, engine.revision())
                            && measurement.viewport == viewport
                            && measurement.available == available
                    })
                    .map(|measurement| measurement.size)
            });
            let measured = retained.or_else(|| {
                // A natural probe expands scrollers; only final layout may clamp offsets.
                let scroll_offsets: Vec<_> = self
                    .nodes()
                    .filter(|node| self.element_within(node.id, root))
                    .filter_map(|node| {
                        let view = crate::layout::engine::LayoutStore::view(self, node.id)?;
                        view.layout
                            .clip
                            .is_scroll_container()
                            .then_some((node.id, view.layout.scroll))
                    })
                    .collect();
                let measured = engine.layout_detached(
                    self,
                    root,
                    available,
                    DetachedLayout {
                        origin: Point::ZERO,
                        viewport,
                        width: None,
                        height: None,
                    },
                );
                for (node, offset) in scroll_offsets {
                    crate::layout::engine::LayoutStore::set_scroll(self, node, offset);
                }
                if let Some(size) = measured
                    && let Some(popup) = self.popups.get_mut(&path)
                {
                    popup.measurement = Some(PopupMeasurement {
                        revision: engine.revision().clone(),
                        viewport,
                        available,
                        size,
                    });
                }
                measured
            });
            let Some(mut size) = measured else {
                log::warn!("popup content layout failed");
                if let Some(popup) = self.popups.get_mut(&path) {
                    popup.available = false;
                }
                self.commit_popups();
                continue;
            };
            if let Some(popup) = self.popups.get_mut(&path) {
                let key = PopupLayoutKey {
                    anchor,
                    size,
                    bounds,
                    side: policy.side,
                    align: policy.align,
                    gap: policy.gap,
                    fit: policy.fit,
                    presentation,
                    constrained: policy.constrain_to_bounds,
                };
                if popup.layout_key.as_ref() != Some(&key) {
                    popup.configured = None;
                    popup.layout_key = Some(key);
                }
            }
            let mut side = policy.side;
            let mut constrained_bounds = None;
            if policy.constrain_to_bounds
                && let Some(bounds) = bounds
            {
                let mut room = bounds;
                if viewport_anchor.is_none() {
                    use crate::layout::Side;
                    room = anchor_side_bounds(anchor, bounds, side, policy.gap);
                    let vertical = matches!(side, Side::Above | Side::Below);
                    let extent = |size: Size| if vertical { size.h } else { size.w };
                    let opposite = match side {
                        Side::Below => Side::Above,
                        Side::Above => Side::Below,
                        Side::Left => Side::Right,
                        Side::Right => Side::Left,
                    };
                    let other = anchor_side_bounds(anchor, bounds, opposite, policy.gap);
                    if policy.fit.flip_along
                        && extent(size) > extent(room.size)
                        && extent(other.size) > extent(room.size)
                    {
                        side = opposite;
                        room = other;
                    }
                }
                size.w = size.w.min(room.size.w);
                size.h = size.h.min(room.size.h);
                constrained_bounds = Some(room);
            }
            let configured = (!in_parent && policy.constrain_to_bounds)
                .then(|| self.popups.get(&path).and_then(|popup| popup.configured))
                .flatten();
            let placed = if let Some(configured) = configured {
                size = configured.size;
                configured
            } else if let Some(bounds) = constrained_bounds.filter(|_| viewport_anchor.is_none()) {
                let mut fit = policy.fit;
                fit.flip_along = false;
                crate::layout::place_anchored(
                    anchor,
                    size,
                    side,
                    policy.align,
                    policy.gap,
                    fit,
                    bounds,
                )
            } else {
                match viewport_anchor {
                    Some(anchor) => crate::layout::place_in_viewport(
                        parent_viewport,
                        size,
                        anchor,
                        policy.gap,
                        policy.fit,
                    ),
                    None => crate::layout::overlay_rect(
                        self,
                        OverlayPlacement {
                            anchor: crate::layout::Anchor::Point(anchor.origin),
                            side: policy.side,
                            align: policy.align,
                            offset: policy.gap,
                            flip: policy.fit.flip_along,
                            match_anchor_width: false,
                            match_anchor_height: false,
                            min_width: 0.0,
                            presentation,
                        },
                        if in_parent {
                            Presentation::Parent
                        } else {
                            presentation
                        },
                        parent_viewport,
                        anchor,
                        size,
                    ),
                }
            };
            let panel_viewport = if in_parent {
                parent_viewport
            } else {
                Rect::from_origin_size(placed.origin, placed.size)
            };
            let layout = DetachedLayout {
                origin: placed.origin,
                viewport: panel_viewport,
                width: Some(size.w),
                height: Some(size.h),
            };
            let unchanged = retained.is_some()
                && self.popups.get(&path).is_some_and(|popup| {
                    popup.placement.as_ref().is_some_and(|placement| {
                        std::rc::Rc::ptr_eq(&placement.revision, engine.revision())
                            && placement.available == available
                            && placement.layout == layout
                    })
                });
            if unchanged {
                engine.refresh_scrolls(self, root);
            } else {
                if engine
                    .layout_detached(self, root, available, layout)
                    .is_none()
                {
                    log::warn!("popup placement layout failed");
                    if let Some(popup) = self.popups.get_mut(&path) {
                        popup.available = false;
                    }
                    self.commit_popups();
                    continue;
                }
                if let Some(popup) = self.popups.get_mut(&path) {
                    popup.placement = Some(PopupPlacement {
                        revision: engine.revision().clone(),
                        available,
                        layout,
                    });
                }
            }
            engine.layout_virtual_slots(self, root, panel_viewport);
            let mut solved = vec![root];
            while let Some(id) = solved.pop() {
                solved.extend(
                    (0..crate::layout::engine::LayoutStore::child_count(self, id)).filter_map(
                        |index| crate::layout::engine::LayoutStore::child_at(self, id, index),
                    ),
                );
                if let Some(node) = self.node_mut(id) {
                    node.element.state.layout.dirty = false;
                }
            }
            engine.remember_scrolls(self, root);
            accumulate_offsets(self, root, Point::ZERO);
            compute_masks(self, root, panel_viewport, panel_viewport, panel_viewport);
            if presentation != Presentation::Parent {
                self.record_platform_panel(PlatformPanel {
                    node: root,
                    anchor,
                    rect: placed,
                    side,
                    align: policy.align,
                    offset: policy.gap,
                    window: presentation == Presentation::Window,
                    interactive: policy.interactive,
                    constrain_to_bounds: policy.constrain_to_bounds,
                    modal: policy.modal && policy.interactive,
                    title: policy.window_title.clone(),
                });
            }
        }
        self.refresh_popup_anchors();
    }

    pub(super) fn popup_scope_active(&self, path: Id) -> bool {
        let mut current = Some(path);
        while let Some(scope) = current.and_then(|path| self.scopes.get(&path)) {
            if self.popups.get(&scope.path).is_some_and(|popup| {
                !popup.available
                    || !self.popup_allows(popup.root)
                    || !self.popup_accepts_input(popup.root)
            }) {
                return false;
            }
            current = Some(scope.parent);
        }
        true
    }

    #[doc(hidden)]
    pub fn refresh_popup_anchors(&mut self) {
        if self.popups.is_empty() {
            return;
        }
        loop {
            let invalid: Vec<_> = self
                .popups
                .iter()
                .filter_map(|(path, popup)| {
                    let declaration = self.scopes.get(path)?.popup.as_ref()?;
                    let valid = declaration.policy.gap.is_finite()
                        && declaration.policy.gap >= 0.0
                        && match &popup.anchor {
                            PopupAnchor::Point(point) => point.x.is_finite() && point.y.is_finite(),
                            PopupAnchor::Viewport(_) => true,
                            PopupAnchor::Element(_) => popup
                                .captured
                                .as_ref()
                                .and_then(|target| self.resolve_target(target).ok())
                                .is_some_and(|target| self.anchor_has_geometry(target)),
                        };
                    (popup.available && !valid).then_some(*path)
                })
                .collect();
            if invalid.is_empty() {
                break;
            }
            for path in invalid {
                if let Some(popup) = self.popups.get_mut(&path) {
                    log::warn!("popup anchor geometry or gap is unavailable");
                    popup.available = false;
                }
            }
            self.commit_popups();
        }
        self.refresh_focus_members();
    }

    fn anchor_has_geometry(&self, target: NodeId) -> bool {
        if self
            .node(target)
            .is_none_or(|node| !node.element.state.layout.has_box)
        {
            return false;
        }
        let mut current = Some(target);
        let mut transform = crate::render::draw::Transform::IDENTITY;
        while let Some(id) = current {
            let Some(node) = self.node(id) else {
                return false;
            };
            if node.held || node.element.paint.hidden || !self.popup_allows(id) {
                return false;
            }
            let Some(own) = crate::render::transform::element_transform(&node.element) else {
                return false;
            };
            transform = own.then(transform);
            current = self.visual_parent(id);
        }
        transform.inverse().is_some()
    }

    #[doc(hidden)]
    pub fn notify_unavailable_popups(&mut self) {
        let notifications: Vec<_> = self
            .popups
            .iter_mut()
            .filter_map(|(path, popup)| {
                if popup.available || popup.notified {
                    return None;
                }
                popup.notified = true;
                self.scopes
                    .get(path)?
                    .popup
                    .as_ref()?
                    .on_dismiss
                    .clone()
                    .map(|callback| (*path, popup.region, callback))
            })
            .collect();
        for (path, region, callback) in notifications {
            if self
                .scopes
                .get(&path)
                .is_some_and(|scope| scope.output == region)
            {
                callback.emit(PopupDismissReason::AnchorUnavailable);
            }
        }
    }
}
