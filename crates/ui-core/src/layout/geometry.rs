use crate::foundation::geom::{Point, Rect, Size};
use crate::foundation::id::NodeId;
use crate::layout::engine::LayoutStore;
use crate::layout::{Clip, LenInsets, Overflow};

fn apply_clip(mask: Rect, rect: Rect, clip: Clip) -> Rect {
    let (left, right) = if clip.x == Overflow::Visible {
        (mask.min_x(), mask.max_x())
    } else {
        (
            mask.min_x().max(rect.min_x()),
            mask.max_x().min(rect.max_x()),
        )
    };
    let (top, bottom) = if clip.y == Overflow::Visible {
        (mask.min_y(), mask.max_y())
    } else {
        (
            mask.min_y().max(rect.min_y()),
            mask.max_y().min(rect.max_y()),
        )
    };
    Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

fn focus_clip(clip: Clip) -> Clip {
    let unclip = |overflow| {
        if overflow == Overflow::Scroll {
            Overflow::Visible
        } else {
            overflow
        }
    };
    Clip {
        x: unclip(clip.x),
        y: unclip(clip.y),
    }
}

fn parent_content_box(tree: &impl LayoutStore, node: NodeId) -> Size {
    let Some(parent) = tree
        .geometry(node)
        .and_then(|node| node.parent)
        .and_then(|parent| tree.geometry(parent))
    else {
        return Size::ZERO;
    };
    let inset = parent.used_inset;
    Size::new(
        (parent.rect.size.w - inset.left - inset.right).max(0.0),
        (parent.rect.size.h - inset.top - inset.bottom).max(0.0),
    )
}

pub(super) fn shift_subtree(tree: &mut impl LayoutStore, node: NodeId, delta: Point) {
    if delta == Point::ZERO {
        return;
    }
    for child in tree.layout_children(node) {
        if let Some(view) = tree.geometry(child) {
            tree.set_geometry_rect(child, view.rect.translate(delta));
        }
        shift_subtree(tree, child, delta);
    }
}

pub(crate) fn relative_shift(inset: &LenInsets, containing_block: Size) -> Point {
    let inset = inset.resolve(containing_block);
    let horizontal = if inset.left.is_finite() {
        inset.left
    } else if inset.right.is_finite() {
        -inset.right
    } else {
        0.0
    };
    let vertical = if inset.top.is_finite() {
        inset.top
    } else if inset.bottom.is_finite() {
        -inset.bottom
    } else {
        0.0
    };
    Point::new(horizontal, vertical)
}

pub(super) fn pending_offset(tree: &impl LayoutStore, node: NodeId) -> Point {
    let mut sum = Point::ZERO;
    let mut next = Some(node);
    while let Some(current) = next {
        let Some(node) = tree.geometry(current) else {
            break;
        };
        let shift = tree.relative_offset(current, parent_content_box(tree, current));
        sum = Point::new(
            sum.x + node.local_offset.x + shift.x,
            sum.y + node.local_offset.y + shift.y,
        );
        next = node.parent;
    }
    sum
}

pub(crate) fn accumulate_offsets(tree: &mut impl LayoutStore, node: NodeId, inherited: Point) {
    let own = {
        let Some(view) = tree.geometry(node) else {
            return;
        };
        let shift = tree.relative_offset(node, parent_content_box(tree, node));
        Point::new(
            inherited.x + view.local_offset.x + shift.x,
            inherited.y + view.local_offset.y + shift.y,
        )
    };
    tree.set_geometry_offset(node, own);
    for child in tree.layout_children(node) {
        accumulate_offsets(tree, child, own);
    }
}

pub(crate) fn compute_masks(
    tree: &mut impl LayoutStore,
    node: NodeId,
    parent_mask: Rect,
    parent_focus: Rect,
    viewport: Rect,
) {
    tree.set_clip_viewport(node, viewport);
    let Some(view) = tree.geometry(node) else {
        return;
    };
    let visual = view.visual_rect();
    let clip = view.clip;
    let detached = view.detached;
    let lifted = view.lifted;
    let base = if detached {
        visual
    } else if lifted {
        viewport
    } else {
        parent_mask
    };
    let focus_base = if detached {
        visual
    } else if lifted {
        viewport
    } else {
        parent_focus
    };
    let mask = apply_clip(base, visual, clip);
    let focus_mask = apply_clip(focus_base, visual, focus_clip(clip));
    tree.set_geometry_masks(node, mask, focus_mask);
    for child in tree.layout_children(node) {
        compute_masks(tree, child, mask, focus_mask, viewport);
    }
}
