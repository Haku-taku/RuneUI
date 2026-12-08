use crate::foundation::geom::{Point, Rect, Size};
use crate::foundation::id::NodeId;
use crate::layout::engine::{LayoutStore, TextMeasure};
use crate::layout::geometry::pending_offset;
use crate::layout::taffy::{DetachedLayout, TaffyLayout};
use crate::layout::{Anchor, Flow, OverlayPlacement, PlatformPanel, Presentation, Side};

pub(crate) fn panel_host(tree: &impl LayoutStore, node: NodeId) -> Option<NodeId> {
    let mut current = tree.logical_parent(node);
    while let Some(ancestor) = current {
        if tree
            .platform_panels()
            .iter()
            .any(|panel| panel.node == ancestor)
            && !tree.panel_surface_refused(ancestor)
        {
            return Some(ancestor);
        }
        current = tree.logical_parent(ancestor);
    }
    None
}

pub(crate) fn preferred_presentation(
    tree: &impl LayoutStore,
    node: NodeId,
    preference: Presentation,
) -> Presentation {
    if !tree.panel_surfaces() {
        Presentation::Parent
    } else if preference == Presentation::Parent && panel_host(tree, node).is_some() {
        Presentation::Platform
    } else {
        preference
    }
}

pub(super) fn modal_target_rect(
    tree: &impl LayoutStore,
    node: NodeId,
    target: crate::tree::ModalTarget,
) -> Option<Rect> {
    let root = tree.root()?;
    if node == root {
        return None;
    }
    let window = tree.view(root)?.rect;
    if target == crate::tree::ModalTarget::Global {
        return Some(window);
    }
    let mut current = tree.view(node)?.parent;
    while let Some(host) = current {
        let view = tree.view(host)?;
        if view.layout.modal_host {
            return Some(view.rect);
        }
        current = view.parent;
    }
    Some(window)
}

pub(super) fn place_detached<M: TextMeasure>(
    engine: &mut TaffyLayout<M>,
    tree: &mut impl LayoutStore,
    node: NodeId,
) -> Option<()> {
    for index in 0..tree.child_count(node) {
        let Some(child) = tree.child_at(node, index) else {
            continue;
        };
        let Some(view) = tree.view(child) else {
            continue;
        };
        let layout = view.layout;
        let viewport = tree
            .root()
            .and_then(|root| tree.view(root).map(|view| view.rect))
            .unwrap_or(Rect::ZERO);
        if let Some(overlay) = layout.placement.overlay {
            place_overlay(engine, tree, child, overlay, viewport)?;
        } else if let Some(target) = layout.modal {
            if let Some(rect) = modal_target_rect(tree, child, target) {
                engine.layout_detached(
                    tree,
                    child,
                    rect.size,
                    DetachedLayout {
                        origin: rect.origin,
                        viewport,
                        width: Some(rect.size.w),
                        height: Some(rect.size.h),
                    },
                )?;
            }
        } else if layout.flow == Flow::Overlay && !tree.out_of_flow(child) {
            let rect = view.rect;
            let origin = view
                .parent
                .and_then(|parent| tree.view(parent))
                .map(|parent| {
                    Point::new(
                        parent.rect.origin.x + parent.used_inset.left - parent.layout.scroll.x,
                        parent.rect.origin.y + parent.used_inset.top - parent.layout.scroll.y,
                    )
                })
                .unwrap_or(rect.origin);
            engine.layout_detached(
                tree,
                child,
                rect.size,
                DetachedLayout {
                    origin,
                    viewport,
                    width: Some(rect.size.w),
                    height: Some(rect.size.h),
                },
            )?;
        }
        place_detached(engine, tree, child)?;
    }
    Some(())
}

fn place_overlay<M: TextMeasure>(
    engine: &mut TaffyLayout<M>,
    tree: &mut impl LayoutStore,
    node: NodeId,
    overlay: OverlayPlacement,
    viewport: Rect,
) -> Option<()> {
    let presentation = preferred_presentation(tree, node, overlay.presentation);
    let viewport = panel_host(tree, node)
        .and_then(|parent| {
            tree.platform_panels()
                .iter()
                .find(|panel| panel.node == parent)
        })
        .map_or(viewport, |panel| panel.rect);
    let placement = if tree.panel_surface_refused(node) {
        Presentation::Parent
    } else {
        presentation
    };
    let visual_viewport = tree
        .root()
        .map(|root| viewport.translate(pending_offset(tree, root)))
        .unwrap_or(viewport);
    let anchor = match overlay.anchor {
        Anchor::Node(id) => tree.find_by_id(id).and_then(|anchor| {
            tree.view(anchor)
                .map(|view| view.rect.translate(pending_offset(tree, anchor)))
        }),
        Anchor::Point(point) => Some(Rect::from_origin_size(point, Size::ZERO)),
    }
    .unwrap_or(Rect::from_origin_size(visual_viewport.origin, Size::ZERO));
    let room = if placement == Presentation::Parent {
        viewport.size
    } else {
        Size::new(f32::INFINITY, f32::INFINITY)
    };
    let width = (overlay.match_anchor_width && anchor.size.w > 0.0)
        .then_some(anchor.size.w.max(overlay.min_width));
    let height = (overlay.match_anchor_height && anchor.size.h > 0.0).then_some(anchor.size.h);
    let own = pending_offset(tree, node);
    let layout = DetachedLayout {
        origin: Point::ZERO,
        viewport,
        width,
        height,
    };
    let size = engine.layout_detached(
        tree,
        node,
        Size::new(width.unwrap_or(room.w), height.unwrap_or(room.h)),
        layout,
    )?;
    let rect = overlay_rect(tree, overlay, placement, visual_viewport, anchor, size);
    engine.layout_detached(
        tree,
        node,
        room,
        DetachedLayout {
            origin: Point::new(rect.origin.x - own.x, rect.origin.y - own.y),
            viewport,
            width: Some(size.w),
            height: Some(size.h),
        },
    )?;
    if presentation != Presentation::Parent {
        let title = tree
            .view(node)
            .and_then(|view| view.window_title)
            .map(str::to_owned);
        tree.record_platform_panel(PlatformPanel {
            node,
            anchor,
            rect,
            side: overlay.side,
            align: overlay.align,
            offset: overlay.offset,
            window: presentation == Presentation::Window,
            interactive: true,
            constrain_to_bounds: false,
            modal: false,
            title,
        });
    }
    Some(())
}

pub(crate) fn overlay_rect(
    tree: &impl LayoutStore,
    overlay: OverlayPlacement,
    presentation: Presentation,
    viewport: Rect,
    anchor: Rect,
    size: Size,
) -> Rect {
    if presentation != Presentation::Parent
        && let Some(bounds) = tree.output_bounds()
    {
        return crate::layout::place_anchored(
            anchor,
            size,
            overlay.side,
            overlay.align,
            overlay.offset,
            crate::layout::Fit::FLIP_AND_SLIDE,
            bounds,
        );
    }
    let at = |side| super::preferred(anchor, size, side, overlay.align, overlay.offset);
    let fits = |rect: Rect| {
        rect.min_x() >= viewport.min_x() - 0.01
            && rect.min_y() >= viewport.min_y() - 0.01
            && rect.max_x() <= viewport.max_x() + 0.01
            && rect.max_y() <= viewport.max_y() + 0.01
    };
    let mut rect = at(overlay.side);
    if presentation == Presentation::Parent {
        if overlay.flip && !fits(rect) {
            let opposite = match overlay.side {
                Side::Below => Side::Above,
                Side::Above => Side::Below,
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            };
            let flipped = at(opposite);
            if fits(flipped) {
                rect = flipped;
            }
        }
        rect.origin.x = rect.origin.x.clamp(
            viewport.min_x(),
            (viewport.max_x() - size.w).max(viewport.min_x()),
        );
        rect.origin.y = rect.origin.y.clamp(
            viewport.min_y(),
            (viewport.max_y() - size.h).max(viewport.min_y()),
        );
    }
    rect
}
