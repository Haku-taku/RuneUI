use std::sync::Arc;

use crate::foundation::geom::{Point, Rect};
use crate::layout::{Calculation, Len};
use crate::render::draw::Transform;

/// An ordered operation in the affine transform subset.
#[derive(Clone, Debug, PartialEq)]
pub enum TransformOperation {
    Translate {
        x: Len,
        y: Len,
    },
    Scale {
        x: f32,
        y: f32,
    },
    /// A clockwise turn in radians.
    Rotate(f32),
}

/// An immutable computed transform list; percentage leaves remain unresolved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransformList(Option<Arc<[TransformOperation]>>);

impl TransformList {
    pub const NONE: Self = Self(None);

    pub fn new(operations: impl IntoIterator<Item = TransformOperation>) -> Self {
        let operations: Vec<_> = operations.into_iter().collect();
        if operations.is_empty() {
            Self::NONE
        } else {
            Self(Some(operations.into()))
        }
    }

    pub fn operations(&self) -> &[TransformOperation] {
        self.0.as_deref().unwrap_or(&[])
    }

    /// Interpolate compatible operations, padding the shorter list with identities.
    ///
    /// Incompatible lists require a matrix fallback outside this renderer's subset.
    pub fn interpolate(&self, target: &Self, progress: f32) -> Option<Self> {
        if !progress.is_finite() {
            return None;
        }
        let source = self.operations();
        let destination = target.operations();
        let mut operations = Vec::with_capacity(source.len().max(destination.len()));
        for index in 0..source.len().max(destination.len()) {
            let operation = match (source.get(index), destination.get(index)) {
                (
                    Some(TransformOperation::Translate {
                        x: left_x,
                        y: left_y,
                    }),
                    Some(TransformOperation::Translate {
                        x: right_x,
                        y: right_y,
                    }),
                ) => TransformOperation::Translate {
                    x: interpolate_length(left_x, right_x, progress)?,
                    y: interpolate_length(left_y, right_y, progress)?,
                },
                (
                    Some(TransformOperation::Scale {
                        x: left_x,
                        y: left_y,
                    }),
                    Some(TransformOperation::Scale {
                        x: right_x,
                        y: right_y,
                    }),
                ) => TransformOperation::Scale {
                    x: left_x + (right_x - left_x) * progress,
                    y: left_y + (right_y - left_y) * progress,
                },
                (
                    Some(TransformOperation::Rotate(left)),
                    Some(TransformOperation::Rotate(right)),
                ) => TransformOperation::Rotate(left + (right - left) * progress),
                (Some(operation), None) => interpolate_identity(operation, 1.0 - progress)?,
                (None, Some(operation)) => interpolate_identity(operation, progress)?,
                _ => return None,
            };
            operations.push(operation);
        }
        if progress <= 0.0 {
            Some(self.clone())
        } else if progress >= 1.0 {
            Some(target.clone())
        } else {
            Some(Self::new(operations))
        }
    }

    /// Resolve around the origin in this element's border box, not its parent.
    pub fn resolve(&self, reference: Rect, origin: &TransformOrigin) -> Option<Transform> {
        let pivot = Point::new(
            reference.origin.x + origin.x.resolve(Some(reference.size.w))?,
            reference.origin.y + origin.y.resolve(Some(reference.size.h))?,
        );
        let mut transform = Transform::IDENTITY;
        for operation in self.operations() {
            let operation = match operation {
                TransformOperation::Translate { x, y } => Transform::translate(
                    x.resolve(Some(reference.size.w))?,
                    y.resolve(Some(reference.size.h))?,
                ),
                TransformOperation::Scale { x, y } if x.is_finite() && y.is_finite() => {
                    Transform::scale(*x, *y)
                }
                TransformOperation::Scale { .. } => return None,
                TransformOperation::Rotate(radians) if radians.is_finite() => {
                    Transform::rotate(*radians)
                }
                TransformOperation::Rotate(_) => return None,
            };
            transform = transform.then(operation);
        }
        transform = Transform::about_point(pivot, transform);
        transform.inverse()?;
        Some(transform)
    }
}

/// A border-box-relative transform origin; the standard initial value is centre.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformOrigin {
    pub x: Len,
    pub y: Len,
}

impl TransformOrigin {
    pub const CENTER: Self = Self {
        x: Len::Pct(50.0),
        y: Len::Pct(50.0),
    };

    pub(crate) fn interpolate(&self, target: &Self, progress: f32) -> Option<Self> {
        if !progress.is_finite() {
            return None;
        }
        if progress <= 0.0 {
            return Some(self.clone());
        }
        if progress >= 1.0 {
            return Some(target.clone());
        }
        Some(Self {
            x: interpolate_length(&self.x, &target.x, progress)?,
            y: interpolate_length(&self.y, &target.y, progress)?,
        })
    }
}

impl Default for TransformOrigin {
    fn default() -> Self {
        Self::CENTER
    }
}

pub(crate) fn element_transform(element: &crate::tree::element::ElementData) -> Option<Transform> {
    let reference = element.state.visual_rect();
    let presence = Transform::about(reference.center(), element.state.presence.scale);
    let declared = Transform::about(reference.origin, element.state.paint.current.scale);
    let authored = element
        .state
        .paint
        .current
        .transform
        .resolve(reference, &element.state.paint.current.transform_origin)?;
    let transform = presence.then(declared).then(authored);
    transform.inverse()?;
    Some(transform)
}

pub(crate) fn child_clip(
    visual: Rect,
    clip: crate::layout::Clip,
    transform: Transform,
    viewport: Rect,
) -> Option<Rect> {
    let base = transform.inverse()?.apply_rect(viewport);
    let (left, right) = if clip.x == crate::layout::Overflow::Visible {
        (base.min_x(), base.max_x())
    } else {
        (visual.min_x(), visual.max_x())
    };
    let (top, bottom) = if clip.y == crate::layout::Overflow::Visible {
        (base.min_y(), base.max_y())
    } else {
        (visual.min_y(), visual.max_y())
    };
    Some(Rect::new(
        left,
        top,
        (right - left).max(0.0),
        (bottom - top).max(0.0),
    ))
}

/// The transformed border box clipped in surface space, for native input regions.
pub fn template_bounds(
    reconciler: &crate::tree::reconcile::Reconciler,
    id: crate::NodeId,
) -> Option<Rect> {
    template_clipped_bounds(reconciler, id, false)
}

pub(crate) fn template_clipped_bounds(
    reconciler: &crate::tree::reconcile::Reconciler,
    id: crate::NodeId,
    focus: bool,
) -> Option<Rect> {
    let (transform, clip) = template_geometry_for_focus(reconciler, id, focus)?;
    transform
        .apply_rect(reconciler.node(id)?.element.state.visual_rect())
        .intersection(clip)
}

/// The transformed border box an embedded producer occupies, before surface clipping.
pub fn template_unclipped_node_bounds(
    reconciler: &crate::tree::reconcile::Reconciler,
    id: crate::NodeId,
) -> Option<Rect> {
    template_unclipped_bounds(reconciler, id)
}

/// Map a surface point to the element's border-local space, even during capture.
pub fn template_point(
    reconciler: &crate::tree::reconcile::Reconciler,
    id: crate::NodeId,
    point: Point,
) -> Option<Point> {
    let (transform, _) = template_geometry(reconciler, id)?;
    Some(
        transform.inverse()?.apply_point(point)
            - reconciler.node(id)?.element.state.visual_rect().origin,
    )
}

pub(crate) fn template_unclipped_bounds(
    reconciler: &crate::tree::reconcile::Reconciler,
    id: crate::NodeId,
) -> Option<Rect> {
    let (transform, _) = template_geometry(reconciler, id)?;
    Some(transform.apply_rect(reconciler.node(id)?.element.state.visual_rect()))
}

pub fn template_geometry(
    reconciler: &crate::tree::reconcile::Reconciler,
    id: crate::NodeId,
) -> Option<(Transform, Rect)> {
    template_geometry_for_focus(reconciler, id, false)
}

fn template_geometry_for_focus(
    reconciler: &crate::tree::reconcile::Reconciler,
    id: crate::NodeId,
    focus: bool,
) -> Option<(Transform, Rect)> {
    if reconciler.within_held(id) || !reconciler.popup_allows(id) {
        return None;
    }
    let mut ancestors = Vec::new();
    let mut current = Some(id);
    while let Some(id) = current {
        reconciler.node(id)?;
        ancestors.push(id);
        current = reconciler.visual_parent(id);
    }
    let root = reconciler.node(*ancestors.last()?)?;
    let mut clip = if root.element.state.clip.viewport.is_empty() {
        root.element.state.clip.mask
    } else {
        root.element.state.clip.viewport
    };
    if focus {
        let mut target_transform = Transform::IDENTITY;
        for ancestor in ancestors.iter().rev() {
            let node = reconciler.node(*ancestor)?;
            target_transform = target_transform.then(element_transform(&node.element)?);
        }
        clip = clip
            .union(target_transform.apply_rect(reconciler.node(id)?.element.state.visual_rect()));
    }
    let mut transform = Transform::IDENTITY;
    for ancestor in ancestors.into_iter().rev() {
        let node = reconciler.node(ancestor)?;
        transform = transform.then(element_transform(&node.element)?);
        transform.inverse()?;
        if ancestor == id {
            return Some((transform, clip));
        }
        let mut overflow = node.element.layout.clip;
        if focus {
            if overflow.x.is_scroll_container() {
                overflow.x = crate::layout::Overflow::Visible;
            }
            if overflow.y.is_scroll_container() {
                overflow.y = crate::layout::Overflow::Visible;
            }
        }
        if overflow.clips() {
            let own = child_clip(node.element.state.visual_rect(), overflow, transform, clip)?;
            clip = clip
                .intersection(transform.apply_rect(own))
                .unwrap_or(Rect::ZERO);
        }
    }
    None
}

fn interpolate_identity(
    operation: &TransformOperation,
    progress: f32,
) -> Option<TransformOperation> {
    Some(match operation {
        TransformOperation::Translate { x, y } => TransformOperation::Translate {
            x: interpolate_length(&Len::Px(0.0), x, progress)?,
            y: interpolate_length(&Len::Px(0.0), y, progress)?,
        },
        TransformOperation::Scale { x, y } => TransformOperation::Scale {
            x: 1.0 + (x - 1.0) * progress,
            y: 1.0 + (y - 1.0) * progress,
        },
        TransformOperation::Rotate(radians) => TransformOperation::Rotate(radians * progress),
    })
}

fn interpolate_length(source: &Len, target: &Len, progress: f32) -> Option<Len> {
    match (source, target) {
        (Len::Px(source), Len::Px(target)) => Some(Len::Px(source + (target - source) * progress)),
        (Len::Pct(source), Len::Pct(target)) => {
            Some(Len::Pct(source + (target - source) * progress))
        }
        _ => {
            let calculation = |length: &Len| match length {
                Len::Px(value) => Some(Calculation::px(*value)),
                Len::Pct(value) => Some(Calculation::percentage(*value)),
                Len::Calc(value) => Some(value.clone()),
                Len::Auto => None,
            };
            Some(
                calculation(source)?
                    .scaled(1.0 - progress)
                    .plus(calculation(target)?.scaled(progress))
                    .into(),
            )
        }
    }
}
