//! Draw primitives, the order log, and batch planning.
//!
//! Order and data are stored separately, so a backend can upload a whole typed
//! slice at once. A single `enum Cmd` would force a match per command.

use crate::content::RuntimeContent as Content;
use crate::foundation::geom::{Color, Corners, Insets, Rect};
use crate::foundation::id::{Id, NodeId};
use crate::render::images::ImageScope;

/// Coordinates used to sample a two-stop gradient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientAxis {
    /// Top to bottom.
    Vertical,
    /// Left to right.
    Horizontal,
    /// Distance from the box centre, reaching 1 at its nearest side.
    Radial,
}

/// A two-stop gradient in the primitive's own rect.
///
/// XAML states the stops separately from the brush's extent, and WinUI's elevation borders
/// use both: a 3-unit run at offset 0.33 rather than a ramp across the whole control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub from: Color,
    pub to: Color,
    pub axis: GradientAxis,
    /// Where the near and far stops sit in the gradient's own 0..1 space.
    pub stops: (f32, f32),
    /// `None` spans the whole box; `Some(len)` covers only the first `len` units on the axis.
    pub extent: Option<f32>,
    /// Measure from the far edge inward: WinUI's light theme mirrors its elevation borders.
    pub flip: bool,
}

impl Gradient {
    /// A full-box gradient, near stop at the start and far stop at the end.
    pub const fn new(from: Color, to: Color, axis: GradientAxis) -> Self {
        Self {
            from,
            to,
            axis,
            stops: (0.0, 1.0),
            extent: None,
            flip: false,
        }
    }

    /// Anchor the run at the box's far edge instead of its near edge.
    pub const fn flipped(mut self) -> Self {
        self.flip = true;
        self
    }

    /// Move the two stops inside the gradient's own space.
    pub const fn with_stops(mut self, near: f32, far: f32) -> Self {
        self.stops = (near, far);
        self
    }

    /// Cover only the first `len` units along the axis, holding the far colour after.
    pub const fn over(mut self, len: f32) -> Self {
        self.extent = Some(len);
        self
    }

    /// Colour at `u`, the gradient's own 0..=1 coordinate.
    pub fn at(&self, u: f32) -> Color {
        let (near, far) = self.stops;
        let span = if far > near { far - near } else { 1.0 };
        self.from.lerp(self.to, ((u - near) / span).clamp(0.0, 1.0))
    }

    /// Colour at `pos` units along the axis, in a box `extent` units long.
    pub fn sample(&self, pos: f32, extent: f32) -> Color {
        // A flip mirrors the whole box before the run is measured into it.
        let pos = if self.flip { extent - pos } else { pos };
        let len = self.extent.unwrap_or(extent);
        let u = if len > 0.0 { pos / len } else { 0.0 };
        self.at(u)
    }

    /// Sample in the primitive's logical coordinate space.
    pub fn sample_in(&self, rect: Rect, point: crate::Point) -> Color {
        let local = point - rect.origin;
        let (position, extent) = match self.axis {
            GradientAxis::Vertical => (local.y, rect.size.h),
            GradientAxis::Horizontal => (local.x, rect.size.w),
            GradientAxis::Radial => {
                let offset = local - crate::Point::new(rect.size.w * 0.5, rect.size.h * 0.5);
                (offset.x.hypot(offset.y), rect.size.w.min(rect.size.h) * 0.5)
            }
        };
        self.sample(position, extent)
    }
}

/// How far a press splat grows, and whether it drifts to the node's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InkRadius {
    /// A fixed radius around the press point; the splat never drifts.
    Fixed(f32),
    /// Covers the node: the splat drifts to the centre and grows to half the diagonal.
    Cover,
}

/// Where a ripple takes its rect and curve from: its effective background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InkTarget {
    /// The node's own box and its declared (or inferred) curve.
    Node,
    /// An explicit rect and curve in the node's own space: the control's effective
    /// background, whether or not this frame paints one.
    Rect {
        rect: crate::foundation::geom::Rect,
        corners: crate::foundation::geom::Corners,
    },
    /// The nth shape the node paints, in declaration order: that shape's rect and curve.
    Shape(usize),
    /// A descendant node's box and curve, as Flutter's `getRectCallback`.
    Descendant(Id),
}

/// Press ink the engine splats where a press lands and fades out after release.
///
/// The engine owns the splat's origin and lifetime: `Widget::decl` is a pure function and
/// cannot hold the press point across frames, so a control only states colour and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressInk {
    /// Ink colour; its alpha is the strength the state layer would have.
    pub colour: Color,
    pub radius: InkRadius,
    /// The ink's effective background; the ripple sizes to it and is clipped to it.
    pub target: InkTarget,
    /// Opacity ramp while held; Flutter's `_kFadeInDuration`.
    pub fade_in: crate::reactive::anim::AnimSpec,
    /// Radius and drift; Flutter's `_kRadiusDuration`.
    pub grow: crate::reactive::anim::AnimSpec,
    /// Fade after the press ends.
    pub fade: crate::reactive::anim::AnimSpec,
}

impl PressInk {
    /// Flutter `InkRipple`: 75ms fade-in, 225ms radius on `Curves.ease`, then 375ms from the
    /// release with the fade in its last 150ms — a quick tap still shows the whole splash.
    pub const fn new(colour: Color, radius: InkRadius) -> Self {
        Self::with_target(colour, radius, InkTarget::Node)
    }

    /// Ink sized to and clipped by `target`, its effective background.
    pub const fn with_target(colour: Color, radius: InkRadius, target: InkTarget) -> Self {
        use crate::reactive::anim::{AnimSpec, Easing};
        Self {
            colour,
            radius,
            target,
            fade_in: AnimSpec::new(0.075, Easing::Linear),
            grow: AnimSpec::new(0.225, Easing::Cubic(0.25, 0.1, 0.25, 1.0)),
            fade: AnimSpec::new(0.15, Easing::Linear).delayed(0.225),
        }
    }
}

/// One filled (optionally rounded) box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectPrim {
    pub rect: Rect,
    pub radius: Corners,
    /// Solid colour; also the fallback where `gradient` is unsupported.
    pub fill: Color,
    /// Optional gradient across `rect`; backends that cannot draw it use `fill`.
    pub gradient: Option<Gradient>,
    pub border: Option<(Color, f32)>,
    /// A gradient across the stroke; `border` stays the near-stop fallback.
    pub border_gradient: Option<Gradient>,
    /// Omit the border over this x-range of its top edge, measured from `rect`'s left.
    ///
    /// An outlined field's label cuts this gap; it is a property of the stroke, so it
    /// lives on the primitive rather than in a clip.
    pub notch: Option<(f32, f32)>,
}

/// A filled and/or stroked ellipse, in logical space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EllipsePrim {
    /// Painted extent: the ellipse's rect grown by the stroke's half width.
    pub bounds: Rect,
    /// Centre, in logical space like the sector's.
    pub centre: crate::foundation::geom::Point,
    /// Semi-axes along x and y. A circle is an ellipse whose radii are equal.
    pub radii: (f32, f32),
    /// Stroke width, centred on the curve; zero strokes nothing.
    pub thickness: f32,
    /// Interior colour; transparent leaves the inside empty.
    pub fill: Color,
    /// Stroke colour.
    pub colour: Color,
}

/// One stroked circular arc, with its bounding box for clipping and damage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SectorPrim {
    pub bounds: Rect,
    /// Stroke colour.
    pub colour: Color,
    pub sector: Sector,
}

/// A stroked circular arc, measured in turns clockwise from 3 o'clock.
///
/// Turns rather than radians because the reference (Lottie's `TrimEnd`) expresses arcs
/// that way; a quarter turn is `0.25`, a full ring `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sector {
    /// Centre, relative to `rect`'s origin.
    pub centre: crate::foundation::geom::Point,
    /// Radius of the stroke's outer edge.
    pub radius: f32,
    /// Stroke width, growing inwards.
    pub thickness: f32,
    /// Start and end in turns; the sweep runs clockwise from start to end.
    pub trim: (f32, f32),
    /// Round caps at both ends, as WinUI's `StrokeDashCap="Round"` draws them.
    pub round_caps: bool,
}

impl Sector {
    /// The sweep in turns; a span of one full turn or more is the whole ring.
    ///
    /// `rem_euclid` alone would fold a full turn back to zero, which is how a 100% ring
    /// would vanish.
    pub fn sweep(&self) -> f32 {
        let span = self.trim.1 - self.trim.0;
        if span >= 1.0 {
            1.0
        } else {
            span.rem_euclid(1.0)
        }
    }

    /// The bounding box of the stroke, in the same space as the primitive's `rect`.
    ///
    /// Damage and the vertex quad both round this out to the pixel grid, so the feather's
    /// half pixel is covered without the box carrying a margin of its own.
    pub fn bounds(&self) -> Rect {
        let r = self.radius;
        Rect::new(self.centre.x - r, self.centre.y - r, 2.0 * r, 2.0 * r)
    }
}

/// One stroked segment, in the same logical space as the formula that emitted it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinePrim {
    pub from: crate::foundation::geom::Point,
    pub to: crate::foundation::geom::Point,
    pub thickness: f32,
    pub colour: Color,
}

impl LinePrim {
    /// The segment's painted extent, including the stroke's half width.
    pub fn bounds(&self) -> Rect {
        let half = self.thickness * 0.5;
        let x = self.from.x.min(self.to.x) - half;
        let y = self.from.y.min(self.to.y) - half;
        let right = self.from.x.max(self.to.x) + half;
        let bottom = self.from.y.max(self.to.y) + half;
        Rect::new(x, y, right - x, bottom - y)
    }
}

impl RectPrim {
    /// Colour at a point: the gradient if present, else the solid fill.
    pub fn colour_at(&self, px: f32, py: f32) -> Color {
        match &self.gradient {
            Some(gradient) => gradient.sample_in(self.rect, crate::Point::new(px, py)),
            None => self.fill,
        }
    }

    /// The stroke's colour at a point: its gradient if present, else the solid.
    pub fn border_colour_at(&self, px: f32, py: f32) -> Color {
        let Some((solid, _)) = self.border else {
            return Color::TRANSPARENT;
        };
        match &self.border_gradient {
            Some(gradient) => gradient.sample_in(self.rect, crate::Point::new(px, py)),
            None => solid,
        }
    }

    /// Whether a point, relative to the rect's origin, falls in the stroke's top-edge gap.
    ///
    /// The band is the stroke plus half a pixel: the antialiased skirt reaches past the
    /// nominal width, and leaving it behind draws a hairline under a floating label.
    pub fn in_notch(&self, x: f32, y: f32, width: f32, skirt: f32) -> bool {
        let Some((from, to)) = self.notch else {
            return false;
        };
        x >= from && x <= to && y <= width + 0.5 + skirt.max(0.0)
    }
}

/// Build a flat draw list from a laid-out tree: backgrounds then text, in tree order.
///
/// Every primitive is placed at `visual_rect`, never `rect`: an offset lives only in the
/// visual rect, so painting the layout rect pins every offset child to its parent origin.
pub fn list_from_tree(tree: &crate::tree::Tree, viewport: Rect) -> DrawList {
    let mut list = DrawList::new(viewport);
    for nid in tree.walk() {
        let Some(node) = tree.get(nid) else { continue };
        let visual = node.visual_rect();
        push_shapes(&mut list, nid, node, visual, |_, _| None);
        node.data.paint(&mut crate::content::PaintCtx {
            decorations: Default::default(),
            color: None,
            list: &mut list,
            owner: nid,
            rect: visual,
            padding: node.used_inset,
            blink: None,
        });
    }
    list
}

/// Clear `list` and paint the retained template tree into it, in paint order.
///
/// The list belongs to the frame, not to the tree: the paint pass holds the tree
/// immutably and the list mutably, and keeps no borrow of the declaration's data.
pub fn paint_reconciler_into(
    list: &mut DrawList,
    reconciler: &crate::tree::reconcile::Reconciler,
    viewport: Rect,
) {
    paint_reconciler_with_images(
        list,
        reconciler,
        viewport,
        &mut crate::render::images::ImageTable::default(),
    );
}

/// Paint the retained tree, resolving its declared pictures through `images`.
pub fn paint_reconciler_with_images(
    list: &mut DrawList,
    reconciler: &crate::tree::reconcile::Reconciler,
    viewport: Rect,
    images: &mut crate::render::images::ImageTable,
) {
    let mut compositions = CompositionList::default();
    paint_reconciler_with_images_and_compositions(
        list,
        &mut compositions,
        reconciler,
        viewport,
        images,
    );
}

/// Paint the retained tree and collect its native visual placeholders in paint order.
pub fn paint_reconciler_with_images_and_compositions(
    list: &mut DrawList,
    compositions: &mut CompositionList,
    reconciler: &crate::tree::reconcile::Reconciler,
    viewport: Rect,
    images: &mut crate::render::images::ImageTable,
) {
    // The slots index into the list being repainted, so they are cleared with it.
    images.begin_frame();
    list.clear();
    list.canvas = viewport;
    compositions.clear();
    for root in reconciler.paint_roots() {
        if reconciler.is_promoted(root) {
            continue;
        }
        let scope = if reconciler.is_outgoing_root(root) {
            ImageScope::Outgoing(root)
        } else {
            ImageScope::Live
        };
        push_template_node(
            list,
            compositions,
            reconciler,
            root,
            true,
            false,
            images,
            scope,
            1.0,
        );
    }
    for root in reconciler.promoted_roots() {
        if !reconciler.paint_in_parent(root) {
            continue;
        }
        let mut ancestor = Some(root);
        let mut shell = false;
        while let Some(node) = ancestor.and_then(|id| reconciler.node(id)) {
            if node.held {
                shell = node.paint_shell;
                break;
            }
            ancestor = node.parent;
        }
        let Some(retained) = retained_child_mode(reconciler, root, shell) else {
            continue;
        };
        let mut current = Some(root);
        let mut scope = ImageScope::Live;
        while let Some(id) = current {
            if reconciler.is_outgoing_root(id) {
                scope = ImageScope::Outgoing(id);
                break;
            }
            current = reconciler.node(id).and_then(|node| node.parent);
        }
        push_template_node(
            list,
            compositions,
            reconciler,
            root,
            true,
            retained,
            images,
            scope,
            1.0,
        );
    }
}

/// Paint one platform panel into its own list, rebased on the surface grid.
#[doc(hidden)]
pub fn paint_reconciler_subtree_with_images(
    list: &mut DrawList,
    reconciler: &crate::tree::reconcile::Reconciler,
    root: NodeId,
    canvas: Rect,
    origin: crate::foundation::geom::Point,
    images: &mut crate::render::images::ImageTable,
) {
    let mut compositions = CompositionList::default();
    paint_reconciler_subtree_with_images_and_compositions(
        list,
        &mut compositions,
        reconciler,
        root,
        canvas,
        origin,
        images,
    );
}

/// Paint one platform panel and collect its native visual placeholders.
#[doc(hidden)]
pub fn paint_reconciler_subtree_with_images_and_compositions(
    list: &mut DrawList,
    compositions: &mut CompositionList,
    reconciler: &crate::tree::reconcile::Reconciler,
    root: NodeId,
    canvas: Rect,
    origin: crate::foundation::geom::Point,
    images: &mut crate::render::images::ImageTable,
) {
    images.begin_surface();
    list.clear();
    list.canvas = canvas;
    compositions.clear();
    list.transform = Some(Transform::translate(-origin.x, -origin.y));
    let scope = if reconciler.is_outgoing_root(root) {
        ImageScope::Outgoing(root)
    } else {
        ImageScope::Live
    };
    push_template_node(
        list,
        compositions,
        reconciler,
        root,
        true,
        false,
        images,
        scope,
        1.0,
    );
    for popup in reconciler.promoted_roots() {
        if reconciler.paint_in_surface(popup, Some(root)) {
            push_template_node(
                list,
                compositions,
                reconciler,
                popup,
                true,
                false,
                images,
                scope,
                1.0,
            );
        }
    }
}

fn push_template_node(
    list: &mut DrawList,
    compositions: &mut CompositionList,
    reconciler: &crate::tree::reconcile::Reconciler,
    id: NodeId,
    is_root: bool,
    retained_only: bool,
    images: &mut crate::render::images::ImageTable,
    scope: ImageScope,
    inherited_opacity: f32,
) {
    if !reconciler.popup_allows(id) {
        return;
    }
    let Some(node) = reconciler.node(id) else {
        return;
    };
    if list.clip_now().is_some_and(|clip| clip.is_empty()) && !is_root {
        return;
    }
    let shell = node.paint_shell || retained_only;
    let visual = node.element.state.visual_rect();
    let outer_transform = list.transform;
    let outer_shape = list.shape_scale;
    let Some(own) = crate::render::transform::element_transform(&node.element) else {
        return;
    };
    let composed = outer_transform.unwrap_or(Transform::IDENTITY).then(own);
    if composed.inverse().is_none() {
        return;
    }
    list.transform = Some(composed);
    list.shape_scale *= node.element.state.paint.current.scale
        * node
            .element
            .state
            .paint
            .current
            .transform
            .resolve(visual, &node.element.state.paint.current.transform_origin)
            .map_or(1.0, |transform| transform.mean_scale());
    // Group opacity is not per-primitive alpha: two overlapping opaque children inside a
    // 50% layer must stay uniformly 50%, not darken twice where they overlap. Presence
    // folds into the same layer so an entering subtree fades as one unit.
    let paint = &node.element.paint;
    // `visibility: hidden` suppresses only this element's own paint. Effects and clip
    // still group the subtree, because a visible descendant must paint through them.
    let hidden = paint.hidden;
    let (opacity, effects, offscreen) = match (shell, &node.element.content) {
        (true, _) | (false, None) => (
            node.element.state.paint.current.opacity * node.element.state.presence.alpha,
            paint.effects.clone(),
            paint.offscreen,
        ),
        // A leaf composites its own values; its presence fade rides its paint values.
        (false, Some(_)) => (node.element.state.paint.current.opacity, Vec::new(), false),
    };
    let mut layered = false;
    if opacity < 1.0 || !effects.is_empty() || offscreen {
        let mut chain = effects;
        if opacity < 1.0 {
            chain.push(crate::Effect::opacity(opacity));
        }
        // The layer bounds must cover everything the subtree paints, not just this node's
        // rect: a shadow or a blur reaches past the box it belongs to.
        let reach = crate::EffectReach::of(&chain).actual as f32;
        let bounds = template_subtree_ink(reconciler, id).inflate(reach);
        // A kernel re-reads its neighbours, which is the work worth keeping; an opacity
        // chain is one in-place blend, and a small kernel costs less than the copy.
        let kernel = chain.iter().any(|effect| !effect.kernel.is_identity());
        if offscreen || (kernel && worth_caching(list.canvas, bounds)) {
            list.push_cached_layer(node_cache_key(id), bounds, chain, Corners::ZERO);
        } else {
            list.push_layer(bounds, chain, Corners::ZERO);
        }
        layered = true;
    }
    // Emitted before the shapes: the blur must read the backdrop, not this node's own box.
    if !shell
        && !hidden
        && let Some(blur) = node.element.paint.backdrop_blur
    {
        list.push_backdrop(BackdropEntry {
            owner: id,
            rect: visual,
            // The frost is cut by the same clip as the box it shades.
            clip: composed.inverse().map_or(visual, |inverse| {
                inverse.apply_rect(list.clip_now().unwrap_or(list.canvas))
            }),
            corners: node.element.state.paint.current.radius,
            radius: blur.radius,
            sigma: blur.sigma,
            material: blur.material,
        });
    }
    if !shell && !hidden {
        // Register the textures first: the shape pass may only read the slot table.
        for spec in node
            .element
            .paint
            .shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Box {
                    image: Some(spec), ..
                } => Some(spec),
                _ => None,
            })
        {
            images.prepare_in(scope, list, spec);
        }
        let corners = node.element.state.paint.current.radius;
        let table = &*images;
        push_styled_shapes(
            list,
            id,
            &node.element.paint.shapes,
            &node.element.state.paint,
            visual,
            |spec, dest| table.prim_in(scope, spec, dest, corners),
            StrokeStyles {
                border: node.element.paint.border_style,
                outline: node.element.paint.outline_style,
            },
        );
    }
    if !shell && !hidden {
        node.element
            .state
            .indication
            .paint(&mut crate::IndicationPaintCtx {
                list,
                owner: id,
                rect: visual,
                corners: node.element.state.paint.current.radius,
            });
    }
    // The element's own shapes are above; its content draws what it owns on top.
    if !shell
        && !hidden
        && let Some(content) = &node.element.content
    {
        content.paint(&mut crate::content::PaintCtx {
            decorations: node.element.state.decorations.samples.clone(),
            color: node
                .element
                .paint
                .color
                .map(|_| node.element.state.paint.current.color),
            list,
            owner: id,
            rect: visual,
            padding: node.element.state.layout.used_inset,
            blink: None,
        });
    }
    if !shell
        && !hidden
        && let Some(visual_id) = node.element.paint.external_visual
        && !visual.is_empty()
    {
        let placement = composed.then(Transform::translate(visual.origin.x, visual.origin.y));
        compositions.push(CompositionEntry {
            visual: visual_id,
            rect: visual,
            clip: list.composition_clip(),
            transform: placement,
            opacity: (inherited_opacity * opacity).clamp(0.0, 1.0),
        });
    }
    // A container's clip cuts its subtree and nothing else: CSS's overflow clips
    // content, never the element's own background or shadow.
    let children = reconciler.paint_children(id);
    let declares = node.element.layout.clip.clips() && !children.is_empty();
    if declares {
        list.push_clip_shaped(
            crate::render::transform::child_clip(
                visual,
                node.element.layout.clip,
                composed,
                list.canvas,
            )
            .unwrap_or(Rect::ZERO),
            node.element.state.paint.current.radius,
            visual,
        );
    }
    for child in children {
        if reconciler.is_promoted(*child) {
            continue;
        }
        let Some(child_retained) = retained_child_mode(reconciler, *child, shell) else {
            continue;
        };
        // Descendants inherit their generation's scope. Moving into a retained sibling starts
        // a new one, so the switch only has to be checked at the child boundary.
        let child_scope = if reconciler.is_outgoing_root(*child) {
            ImageScope::Outgoing(*child)
        } else {
            scope
        };
        push_template_node(
            list,
            compositions,
            reconciler,
            *child,
            false,
            child_retained,
            images,
            child_scope,
            inherited_opacity * opacity,
        );
    }
    if declares {
        list.pop_clip();
    }
    if layered {
        list.pop_layer();
    }
    list.transform = outer_transform;
    list.shape_scale = outer_shape;
}

/// How to paint a child of a shell, or `None` when that branch has no retained output.
///
/// A held child owns its own leave stage and paints normally. An unheld child is only a
/// context path to a retained descendant, so it becomes a shell itself. Outside a shell,
/// every child paints normally.
fn retained_child_mode(
    reconciler: &crate::tree::reconcile::Reconciler,
    child: NodeId,
    parent_shell: bool,
) -> Option<bool> {
    if !parent_shell {
        return Some(false);
    }
    if reconciler.node(child).is_some_and(|node| node.held) {
        Some(false)
    } else if reconciler.has_retained_descendant(child) {
        Some(true)
    } else {
        None
    }
}

/// The share of the frame a kernel layer must cover before its output is kept across
/// frames; below it the copy costs more than the kernel it saves.
const EFFECT_CACHE_MIN_SHARE: f32 = 0.25;

/// Whether a kernel layer is large enough that reusing its output beats recomputing it.
fn worth_caching(canvas: Rect, bounds: Rect) -> bool {
    let frame = canvas.size.w * canvas.size.h;
    frame > 0.0 && bounds.size.w * bounds.size.h >= frame * EFFECT_CACHE_MIN_SHARE
}

/// A layer key stable while the node lives and different after a remount.
fn node_cache_key(id: NodeId) -> u64 {
    ((id.generation() as u64) << 32) | id.index() as u64
}

/// Union of the rects this subtree paints, with each node's own effect reach added.
///
/// A layer covers its subtree's pixels rather than the owner's box: a shadowed child or a
/// blurred descendant reaches past the node that hosts the layer.
fn template_subtree_ink(reconciler: &crate::tree::reconcile::Reconciler, id: NodeId) -> Rect {
    let mut acc: Option<Rect> = None;
    let mut stack = vec![(id, Transform::IDENTITY, false)];
    while let Some((current, transform, retained_only)) = stack.pop() {
        let Some(node) = reconciler.node(current) else {
            continue;
        };
        let shell = node.paint_shell || retained_only;
        if !shell {
            let mut ink = node.element.state.visual_rect();
            if let Some(width) = node.element.state.paint.current.outline_width {
                let offset = node
                    .element
                    .state
                    .paint
                    .current
                    .outline_offset
                    .unwrap_or(0.0);
                ink = ink.inflate((width + offset).max(0.0));
            }
            for shadow in node.element.state.paint.current.shadows.as_slice() {
                if !shadow.inset && shadow.colour.a > 0.0 {
                    let extent = node.element.state.visual_rect().inflate(shadow.spread);
                    ink = ink.union(shadow_painted(
                        extent,
                        shadow.blur,
                        shadow.dx,
                        shadow.dy,
                        0.0,
                    ));
                }
            }
            if !node.element.paint.effects.is_empty() {
                ink =
                    ink.inflate(crate::EffectReach::of(&node.element.paint.effects).actual as f32);
            }
            let ink = transform.apply_rect(ink);
            acc = Some(match acc {
                Some(acc) => acc.union(ink),
                None => ink,
            });
        }
        for child in reconciler.paint_children(current) {
            if reconciler.is_promoted(*child) {
                continue;
            }
            let Some(child_retained) = retained_child_mode(reconciler, *child, shell) else {
                continue;
            };
            if let Some(child_node) = reconciler.node(*child)
                && let Some(own) = crate::render::transform::element_transform(&child_node.element)
            {
                stack.push((*child, transform.then(own), child_retained));
            }
        }
    }
    acc.unwrap_or(Rect::ZERO)
}

/// Emit one node's shapes in paint order; `image` resolves a texture slot for box images.
pub fn push_shapes(
    list: &mut DrawList,
    owner: NodeId,
    node: &crate::tree::Node,
    visual: Rect,
    image: impl FnMut(&crate::tree::ImageSpec, Rect) -> Option<ImagePrim>,
) {
    push_shapes_of(list, owner, &node.shapes, &node.paint, visual, image);
}

/// Emit a node's shapes without its outline, leaving the ring for a focus overlay.
pub fn push_shapes_without_outline(
    list: &mut DrawList,
    owner: NodeId,
    node: &crate::tree::Node,
    visual: Rect,
    image: impl FnMut(&crate::tree::ImageSpec, Rect) -> Option<ImagePrim>,
) {
    push_shapes_of_without_outline(list, owner, &node.shapes, &node.paint, visual, image);
}

/// Emit `shapes` for a node at `visual`, its own box taking `paint`'s live fill and curve.
pub fn push_shapes_of(
    list: &mut DrawList,
    owner: NodeId,
    shapes: &[Shape],
    paint: &crate::render::paint::PaintState,
    visual: Rect,
    image: impl FnMut(&crate::tree::ImageSpec, Rect) -> Option<ImagePrim>,
) {
    push_styled_shapes(
        list,
        owner,
        shapes,
        paint,
        visual,
        image,
        StrokeStyles::SOLID,
    );
}

/// Emit `shapes` for a node without its outline.
pub fn push_shapes_of_without_outline(
    list: &mut DrawList,
    owner: NodeId,
    shapes: &[Shape],
    paint: &crate::render::paint::PaintState,
    visual: Rect,
    image: impl FnMut(&crate::tree::ImageSpec, Rect) -> Option<ImagePrim>,
) {
    push_styled_shapes_with(
        list,
        owner,
        shapes,
        paint,
        visual,
        image,
        StrokeStyles::SOLID,
        false,
    );
}

fn push_styled_shapes(
    list: &mut DrawList,
    owner: NodeId,
    shapes: &[Shape],
    paint: &crate::render::paint::PaintState,
    visual: Rect,
    image: impl FnMut(&crate::tree::ImageSpec, Rect) -> Option<ImagePrim>,
    styles: StrokeStyles,
) {
    push_styled_shapes_with(list, owner, shapes, paint, visual, image, styles, true);
}

fn push_styled_shapes_with(
    list: &mut DrawList,
    owner: NodeId,
    shapes: &[Shape],
    paint: &crate::render::paint::PaintState,
    visual: Rect,
    mut image: impl FnMut(&crate::tree::ImageSpec, Rect) -> Option<ImagePrim>,
    styles: StrokeStyles,
    outline: bool,
) {
    let clip = list.clip_now();
    let transform = list.tf();
    // Only the node's own box takes the visual-channel override; decorative shapes keep
    // whatever the declaration gave them.
    let mut box_painted = false;
    for shape in shapes {
        // A shape no clip can show would only be scissored away, and a long document pays
        // that decision on every frame it spends outside the viewport.
        if let Some(clip) = clip {
            let reach = if !box_painted && matches!(shape, Shape::Box { .. }) {
                paint
                    .current
                    .shadows
                    .as_slice()
                    .iter()
                    .filter(|shadow| shadow.colour.a > 0.0)
                    .fold(visual, |area, shadow| {
                        area.union(shadow_painted(
                            visual.inflate(shadow.spread.abs()),
                            shadow.blur,
                            shadow.dx,
                            shadow.dy,
                            0.0,
                        ))
                    })
            } else {
                shape.bounds(visual)
            };
            let reach = transform.map_or(reach, |t| t.apply_rect(reach));
            if !reach
                .intersection(clip)
                .is_some_and(|seen| !seen.is_empty())
            {
                if matches!(shape, Shape::Box { .. }) {
                    box_painted = true;
                }
                continue;
            }
        }
        match shape {
            Shape::Box {
                corners,
                fill,
                gradient,
                border,
                shadow,
                image: spec,
            } => {
                let own_box = !box_painted;
                let corners = if own_box {
                    paint.current.radius
                } else {
                    *corners
                };
                let fill = if own_box { paint.current.fill } else { *fill };
                let shadows = if own_box {
                    paint.current.shadows.as_slice()
                } else {
                    shadow
                        .as_ref()
                        .map_or(&[][..], |shadows| shadows.as_slice())
                };
                let layers = || shadows.iter().copied();
                let border = border.map(|(color, width)| {
                    let width = if own_box {
                        paint.current.border_width.unwrap_or(width)
                    } else {
                        width
                    };
                    (
                        if own_box {
                            paint.current.border_color.unwrap_or(color)
                        } else {
                            color
                        },
                        width,
                    )
                });
                let stroke_style = if own_box {
                    styles.border
                } else {
                    StrokeStyle::Solid
                };
                let patterned = stroke_style != StrokeStyle::Solid && border.is_some();
                box_painted = true;
                for sh in layers()
                    .rev()
                    .filter(|shadow| !shadow.inset && shadow.colour.a > 0.0)
                {
                    if visual.inflate(sh.spread).is_empty() {
                        continue;
                    }
                    list.push_shadow(
                        owner,
                        ShadowPrim {
                            rect: visual.inflate(sh.spread),
                            corners: shadow_corners(corners, sh.spread),
                            colour: sh.colour,
                            blur: sh.blur,
                            dx: sh.dx,
                            dy: sh.dy,
                            ring: 0.0,
                            bound: Some(ShadowBound {
                                rect: visual,
                                corners,
                                side: ShadowSide::Outer,
                            }),
                        },
                    );
                }
                list.push_rect(
                    owner,
                    RectPrim {
                        rect: visual,
                        radius: corners,
                        fill,
                        gradient: *gradient,
                        border: (!patterned).then_some(border).flatten(),
                        border_gradient: None,
                        notch: None,
                    },
                );
                if patterned && let Some((colour, width)) = border {
                    push_stroke_pattern(list, owner, visual, corners, colour, width, stroke_style);
                }
                // CSS paints an inset shadow above the background and below the content.
                for sh in layers()
                    .rev()
                    .filter(|shadow| shadow.inset && shadow.colour.a > 0.0)
                {
                    let border_width = border.map_or(0.0, |(_, width)| width);
                    let edge = visual.inflate(-border_width);
                    let inner = edge.inflate(-sh.spread);
                    if !inner.is_empty() {
                        list.push_shadow(
                            owner,
                            ShadowPrim {
                                rect: inner,
                                corners: shadow_corners(corners, -border_width - sh.spread),
                                colour: sh.colour,
                                blur: sh.blur,
                                dx: sh.dx,
                                dy: sh.dy,
                                ring: 0.0,
                                bound: Some(ShadowBound {
                                    rect: edge,
                                    corners: shadow_corners(corners, -border_width),
                                    side: ShadowSide::Inset,
                                }),
                            },
                        );
                    } else if !edge.is_empty() {
                        list.push_rect(
                            owner,
                            RectPrim {
                                rect: edge,
                                radius: shadow_corners(corners, -border_width),
                                fill: sh.colour,
                                gradient: None,
                                border: None,
                                border_gradient: None,
                                notch: None,
                            },
                        );
                    }
                }
                if let Some(spec) = spec
                    && let Some(prim) = image(spec, visual)
                {
                    list.push_image_prim(owner, prim);
                }
            }
            Shape::Rect {
                rect,
                corners,
                fill,
                gradient,
                border,
            } => {
                list.push_rect(
                    owner,
                    RectPrim {
                        rect: rect.translate(visual.origin),
                        radius: *corners,
                        fill: *fill,
                        gradient: *gradient,
                        border: *border,
                        border_gradient: None,
                        notch: None,
                    },
                );
            }
            Shape::Shadow {
                rect,
                corners,
                colour,
                blur,
                dy,
                ring,
            } => {
                list.push_shadow(
                    owner,
                    ShadowPrim {
                        rect: rect.translate(visual.origin),
                        corners: *corners,
                        colour: *colour,
                        blur: *blur,
                        dx: 0.0,
                        dy: *dy,
                        ring: *ring,
                        bound: None,
                    },
                );
            }
            Shape::Outline {
                corners,
                colour,
                gradient,
                width,
                gap,
            } => {
                list.push_rect(
                    owner,
                    RectPrim {
                        rect: visual,
                        radius: *corners,
                        fill: Color::TRANSPARENT,
                        gradient: None,
                        border: Some((*colour, *width)),
                        border_gradient: *gradient,
                        notch: *gap,
                    },
                );
            }
            Shape::Ellipse {
                rect,
                thickness,
                fill,
                colour,
            } => {
                let rect = rect.translate(visual.origin);
                let half = thickness * 0.5;
                list.push_ellipse(
                    owner,
                    EllipsePrim {
                        bounds: rect.inflate(half),
                        centre: rect.origin
                            + crate::foundation::geom::Point::new(rect.size.w, rect.size.h) * 0.5,
                        radii: (rect.size.w * 0.5, rect.size.h * 0.5),
                        thickness: *thickness,
                        fill: *fill,
                        colour: *colour,
                    },
                );
            }
            Shape::Line {
                from,
                to,
                thickness,
                colour,
            } => {
                list.push_line(
                    owner,
                    LinePrim {
                        from: *from + visual.origin,
                        to: *to + visual.origin,
                        thickness: *thickness,
                        colour: *colour,
                    },
                );
            }
            Shape::Sector {
                centre,
                radius,
                thickness,
                trim,
                round_caps,
                colour,
            } => {
                let sector = Sector {
                    centre: crate::foundation::geom::Point::new(
                        visual.origin.x + centre.x,
                        visual.origin.y + centre.y,
                    ),
                    radius: *radius,
                    thickness: *thickness,
                    trim: *trim,
                    round_caps: *round_caps,
                };
                list.push_sector(
                    owner,
                    SectorPrim {
                        bounds: sector.bounds(),
                        colour: *colour,
                        sector,
                    },
                );
            }
        }
    }
    if outline {
        push_outline(list, owner, paint, visual, styles.outline);
    }
}

/// Emit a node's outline ring alone, so an overlay can draw it outside every clip.
pub fn push_outline(
    list: &mut DrawList,
    owner: NodeId,
    paint: &crate::render::paint::PaintState,
    visual: Rect,
    style: StrokeStyle,
) {
    let width = paint.current.outline_width.unwrap_or(0.0);
    let offset = paint.current.outline_offset.unwrap_or(0.0);
    // A negative offset pulls the ring inward. The band still needs a positive outer
    // reach; an offset at or past `-width` has no edge this rect primitive can express.
    let reach = width + offset;
    if width <= 0.0 || reach <= 0.0 {
        return;
    }
    let colour = paint.current.outline_color.unwrap_or(Color::TRANSPARENT);
    let ring = visual.inflate(reach);
    let corners = shadow_corners(paint.current.radius, reach);
    if style == StrokeStyle::Solid {
        list.push_rect(
            owner,
            RectPrim {
                rect: ring,
                radius: corners,
                fill: Color::TRANSPARENT,
                gradient: None,
                border: Some((colour, width)),
                border_gradient: None,
                notch: None,
            },
        );
    } else {
        push_stroke_pattern(list, owner, ring, corners, colour, width, style);
    }
}

/// One segment of a rounded-rectangle border path, measured clockwise from the top edge.
#[derive(Clone, Copy)]
enum StrokePiece {
    Line {
        from: crate::foundation::geom::Point,
        to: crate::foundation::geom::Point,
    },
    Arc {
        centre: crate::foundation::geom::Point,
        radius: f32,
        start: f32,
        sweep: f32,
    },
}

impl StrokePiece {
    fn length(self) -> f32 {
        match self {
            Self::Line { from, to } => {
                let dx = to.x - from.x;
                let dy = to.y - from.y;
                (dx * dx + dy * dy).sqrt()
            }
            Self::Arc { radius, sweep, .. } => radius * sweep.abs(),
        }
    }

    fn point_at(self, t: f32) -> crate::foundation::geom::Point {
        match self {
            Self::Line { from, to } => crate::foundation::geom::Point::new(
                from.x + (to.x - from.x) * t,
                from.y + (to.y - from.y) * t,
            ),
            Self::Arc {
                centre,
                radius,
                start,
                sweep,
            } => {
                let angle = start + sweep * t;
                crate::foundation::geom::Point::new(
                    centre.x + radius * angle.cos(),
                    centre.y + radius * angle.sin(),
                )
            }
        }
    }
}

/// Break an own-box or outline stroke into dashes or dots along its rounded path.
///
/// CSS leaves the exact pattern to the UA. This uses a 3:1 dash and one diameter per
/// dot, measured in the stroke's own width so the pattern scales with the border.
fn push_stroke_pattern(
    list: &mut DrawList,
    owner: NodeId,
    rect: Rect,
    corners: Corners,
    colour: Color,
    width: f32,
    style: StrokeStyle,
) {
    if width <= 0.0
        || colour.a <= 0.0
        || style == StrokeStyle::Solid
        || rect.size.w <= width
        || rect.size.h <= width
    {
        return;
    }
    let inset = width * 0.5;
    let path = Rect::new(
        rect.origin.x + inset,
        rect.origin.y + inset,
        rect.size.w - width,
        rect.size.h - width,
    );
    let corners = corners.clamp_to(rect.size);
    let limit = path.size.w.min(path.size.h) * 0.5;
    let [tl, tr, br, bl] = [corners.tl, corners.tr, corners.br, corners.bl]
        .map(|radius| (radius - inset).clamp(0.0, limit));
    let (left, top) = (path.origin.x, path.origin.y);
    let (right, bottom) = (path.max_x(), path.max_y());
    let quarter = std::f32::consts::FRAC_PI_2;
    let pieces = [
        StrokePiece::Line {
            from: crate::foundation::geom::Point::new(left + tl, top),
            to: crate::foundation::geom::Point::new(right - tr, top),
        },
        StrokePiece::Arc {
            centre: crate::foundation::geom::Point::new(right - tr, top + tr),
            radius: tr,
            start: 3.0 * quarter,
            sweep: quarter,
        },
        StrokePiece::Line {
            from: crate::foundation::geom::Point::new(right, top + tr),
            to: crate::foundation::geom::Point::new(right, bottom - br),
        },
        StrokePiece::Arc {
            centre: crate::foundation::geom::Point::new(right - br, bottom - br),
            radius: br,
            start: 0.0,
            sweep: quarter,
        },
        StrokePiece::Line {
            from: crate::foundation::geom::Point::new(right - br, bottom),
            to: crate::foundation::geom::Point::new(left + bl, bottom),
        },
        StrokePiece::Arc {
            centre: crate::foundation::geom::Point::new(left + bl, bottom - bl),
            radius: bl,
            start: quarter,
            sweep: quarter,
        },
        StrokePiece::Line {
            from: crate::foundation::geom::Point::new(left, bottom - bl),
            to: crate::foundation::geom::Point::new(left, top + tl),
        },
        StrokePiece::Arc {
            centre: crate::foundation::geom::Point::new(left + tl, top + tl),
            radius: tl,
            start: 2.0 * quarter,
            sweep: quarter,
        },
    ];
    let total: f32 = pieces.iter().map(|piece| piece.length()).sum();
    if total <= 0.0 {
        return;
    }
    match style {
        StrokeStyle::Solid => {}
        StrokeStyle::Dashed => {
            let dash = (width * 3.0).max(0.5);
            let gap = (width).max(0.5);
            let mut start = 0.0;
            while start < total {
                let end = (start + dash).min(total);
                push_stroke_span(list, owner, &pieces, start, end, colour, width);
                start += dash + gap;
            }
        }
        StrokeStyle::Dotted => {
            let step = (width * 2.0).max(0.5);
            let mut at = 0.0;
            while at < total {
                let point = point_on_stroke(&pieces, at);
                list.push_line(
                    owner,
                    LinePrim {
                        from: point,
                        to: point,
                        thickness: width,
                        colour,
                    },
                );
                at += step;
            }
        }
    }
}

fn point_on_stroke(pieces: &[StrokePiece], distance: f32) -> crate::foundation::geom::Point {
    let mut cursor = 0.0;
    for piece in pieces {
        let length = piece.length();
        if distance <= cursor + length {
            let t = if length > 0.0 {
                ((distance - cursor) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return piece.point_at(t);
        }
        cursor += length;
    }
    pieces
        .last()
        .map_or(crate::foundation::geom::Point::ZERO, |piece| {
            piece.point_at(1.0)
        })
}

fn push_stroke_span(
    list: &mut DrawList,
    owner: NodeId,
    pieces: &[StrokePiece],
    start: f32,
    end: f32,
    colour: Color,
    width: f32,
) {
    let mut cursor = 0.0;
    for piece in pieces {
        let length = piece.length();
        if length > 0.0 && end > cursor && start < cursor + length {
            let from = (start - cursor).max(0.0);
            let to = (end - cursor).min(length);
            if to > from {
                let a = piece.point_at(from / length);
                let b = piece.point_at(to / length);
                match piece {
                    StrokePiece::Line { .. } => {
                        let horizontal = (a.y - b.y).abs() <= 0.01;
                        let dash = if horizontal {
                            Rect::new(a.x.min(b.x), a.y - width * 0.5, (a.x - b.x).abs(), width)
                        } else {
                            Rect::new(a.x - width * 0.5, a.y.min(b.y), width, (a.y - b.y).abs())
                        };
                        list.push_rect(
                            owner,
                            RectPrim {
                                rect: dash,
                                radius: Corners::ZERO,
                                fill: colour,
                                gradient: None,
                                border: None,
                                border_gradient: None,
                                notch: None,
                            },
                        );
                    }
                    StrokePiece::Arc { .. } => {
                        // A short chord is indistinguishable from its arc at dash scale;
                        // the line primitive follows the current transform for free.
                        list.push_line(
                            owner,
                            LinePrim {
                                from: a,
                                to: b,
                                thickness: width,
                                colour,
                            },
                        );
                    }
                }
            }
        }
        cursor += length;
        if cursor >= end {
            break;
        }
    }
}

/// The focus adorner a node asks the engine to draw around itself.
///
/// It is a *post-layout* drawing: the rect is only known after layout, and the adorner
/// deliberately extends past the node's box (`margin` is negative, as WinUI writes it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusVisual {
    /// The outer stroke and its width. WinUI: `FocusVisualPrimaryBrush`, 2 px.
    pub outer: Color,
    pub outer_width: f32,
    /// The inner stroke drawn just inside the outer one. WinUI: `FocusVisualSecondaryBrush`, 1 px.
    pub inner: Color,
    pub inner_width: f32,
    /// How far the adorner reaches outside the node on each side; negative, as XAML writes it.
    pub margin: crate::foundation::geom::Insets,
    /// Extra radius over the node's own, so the two curves stay concentric.
    pub radius: f32,
}

/// A paint-only shape in the node's own space: no identity, no layout slot, no hit target.
/// How an own-box stroke is broken up along its path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

/// The discrete stroke styles that apply to an element's own box and outline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StrokeStyles {
    pub border: StrokeStyle,
    pub outline: StrokeStyle,
}

impl StrokeStyles {
    pub const SOLID: Self = Self {
        border: StrokeStyle::Solid,
        outline: StrokeStyle::Solid,
    };
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// The node's own box: its fill, gradient, border, shadow and image.
    Box {
        corners: Corners,
        fill: Color,
        gradient: Option<Gradient>,
        border: Option<(Color, f32)>,
        shadow: Option<crate::render::paint::ShadowList>,
        image: Option<crate::tree::ImageSpec>,
    },
    /// An explicit rect: circles, pills and thumbnails inside the node's box.
    Rect {
        rect: Rect,
        corners: Corners,
        fill: Color,
        gradient: Option<Gradient>,
        border: Option<(Color, f32)>,
    },
    /// A soft shadow under an explicit rect.
    Shadow {
        rect: Rect,
        corners: Corners,
        colour: Color,
        blur: f32,
        dy: f32,
        /// How deep the casting band is: 0 shadows the whole shape, a positive depth shadows
        /// only its rim, leaving the interior clear for a translucent surface above it.
        ring: f32,
    },
    /// The node's own box drawn as a border only, its top edge interrupted over `gap`:
    /// an outlined field's label notch, measured from the node's left edge.
    Outline {
        corners: Corners,
        colour: Color,
        /// A gradient along the stroke; `colour` stays the near-stop fallback.
        gradient: Option<Gradient>,
        width: f32,
        gap: Option<(f32, f32)>,
    },
    /// A filled and/or stroked ellipse; the stroke is centred on the curve.
    Ellipse {
        rect: Rect,
        thickness: f32,
        fill: Color,
        colour: Color,
    },
    /// A stroked segment: annotation rules and arrows.
    Line {
        from: crate::foundation::geom::Point,
        to: crate::foundation::geom::Point,
        thickness: f32,
        colour: Color,
    },
    /// A stroked circular arc: rings and progress sweeps.
    Sector {
        /// Centre in the node's own space.
        centre: crate::foundation::geom::Point,
        radius: f32,
        thickness: f32,
        trim: (f32, f32),
        round_caps: bool,
        colour: Color,
    },
}

impl Shape {
    /// The area this shape can touch, given the box of the node that owns it.
    pub fn bounds(&self, node: Rect) -> Rect {
        match self {
            // Same extent as the prim it becomes: spread goes into the rect, the rest pads it.
            Shape::Box { shadow, .. } => match shadow {
                Some(shadows) => shadows
                    .as_slice()
                    .iter()
                    .filter(|shadow| shadow.colour.a > 0.0)
                    .fold(node, |area, shadow| {
                        let spread = if shadow.inset {
                            -shadow.spread
                        } else {
                            shadow.spread
                        };
                        area.union(shadow_painted(
                            node.inflate(spread).union(node),
                            shadow.blur,
                            shadow.dx,
                            shadow.dy,
                            0.0,
                        ))
                    }),
                None => node,
            },
            // Sub-shapes are declared in the node's own space, so lift them into absolute.
            Shape::Rect { rect, .. } => rect.translate(node.origin),
            Shape::Shadow {
                rect,
                blur,
                dy,
                ring,
                ..
            } => shadow_painted(rect.translate(node.origin), *blur, 0.0, *dy, *ring),
            Shape::Outline { .. } => node,
            // Sub-shapes and strokes are declared in the node's space too.
            Shape::Ellipse {
                rect, thickness, ..
            } => rect.translate(node.origin).inflate(thickness * 0.5),
            Shape::Line {
                from,
                to,
                thickness,
                ..
            } => LinePrim {
                from: *from + node.origin,
                to: *to + node.origin,
                thickness: *thickness,
                colour: Color::TRANSPARENT,
            }
            .bounds(),
            // The arc is declared in the node's space too.
            Shape::Sector { centre, radius, .. } => Rect::new(
                node.origin.x + centre.x - radius,
                node.origin.y + centre.y - radius,
                2.0 * radius,
                2.0 * radius,
            ),
        }
    }
}

/// A two-dimensional affine transform in the painter's y-down space.
///
/// `x' = m11 * x + m21 * y + tx`, `y' = m12 * x + m22 * y + ty`; the four
/// entries are stored as (m11, m12, m21, m22) so a primitive can upload them
/// as one `float4` and read them back in the same order.
///
/// Paint-only: layout never sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub m11: f32,
    pub m12: f32,
    pub m21: f32,
    pub m22: f32,
    pub tx: f32,
    pub ty: f32,
}

/// Stable identity of a producer-owned compositor visual.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExternalVisualId(pub u64);

/// A native visual's surface-space clip, including its curves where the backend supports them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompositionClip {
    pub rect: Rect,
    pub corners: Corners,
}

/// One compositor visual at its paint-order position.
///
/// `transform` maps the visual's local top-left origin into surface coordinates. The
/// producer owns the pixels; the host applies this record to its native visual tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompositionEntry {
    pub visual: ExternalVisualId,
    pub rect: Rect,
    pub clip: Option<CompositionClip>,
    pub transform: Transform,
    pub opacity: f32,
}

impl CompositionEntry {
    /// The visual's surface-space bounds after its affine and clip, for damage and culling.
    pub fn painted_rect(&self) -> Rect {
        let bounds =
            self.transform
                .apply_rect(Rect::new(0.0, 0.0, self.rect.size.w, self.rect.size.h));
        match self.clip {
            Some(clip) => bounds.intersection(clip.rect).unwrap_or(Rect::ZERO),
            None => bounds,
        }
    }
}

/// Native visual placeholders in paint order; unlike [`DrawList`], this carries no pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompositionList {
    entries: Vec<CompositionEntry>,
}

impl CompositionList {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn push(&mut self, entry: CompositionEntry) {
        self.entries.push(entry);
    }

    pub fn entries(&self) -> &[CompositionEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub fn translate(x: f32, y: f32) -> Self {
        Self {
            tx: x,
            ty: y,
            ..Self::IDENTITY
        }
    }

    pub fn scale(x: f32, y: f32) -> Self {
        Self {
            m11: x,
            m22: y,
            ..Self::IDENTITY
        }
    }

    /// A clockwise turn in the y-down painter's space, in radians.
    pub fn rotate(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self {
            m11: cos,
            m12: sin,
            m21: -sin,
            m22: cos,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// `inner`, then a translation that puts `origin` back where it was.
    pub fn about_point(origin: crate::foundation::geom::Point, inner: Self) -> Self {
        Self::translate(origin.x, origin.y)
            .then(inner)
            .then(Self::translate(-origin.x, -origin.y))
    }

    /// The uniform scale that leaves `origin` where it is.
    pub fn about(origin: crate::foundation::geom::Point, scale: f32) -> Self {
        Self::about_point(origin, Self::scale(scale, scale))
    }

    pub fn is_identity(self) -> bool {
        (self.m11 - 1.0).abs() < 1e-6
            && self.m12.abs() < 1e-6
            && self.m21.abs() < 1e-6
            && (self.m22 - 1.0).abs() < 1e-6
            && self.tx.abs() < 1e-6
            && self.ty.abs() < 1e-6
    }

    /// The scale factor when this is a translation plus a positive uniform scale.
    ///
    /// Such a transform can be baked into axis-aligned primitives; anything
    /// else has to reach the rasteriser as a matrix.
    pub fn similarity_scale(self) -> Option<f32> {
        let close = |a: f32, b: f32| (a - b).abs() <= 1e-5 * a.abs().max(b.abs()).max(1.0);
        (close(self.m12, 0.0)
            && close(self.m21, 0.0)
            && close(self.m11, self.m22)
            && self.m11 > 0.0)
            .then_some(self.m11)
    }

    /// The geometric mean of the axes, for a one-pixel feather and glyph rasters.
    pub fn mean_scale(self) -> f32 {
        self.determinant().abs().sqrt()
    }

    pub fn determinant(self) -> f32 {
        self.m11 * self.m22 - self.m12 * self.m21
    }

    pub fn apply_point(self, p: crate::foundation::geom::Point) -> crate::foundation::geom::Point {
        crate::foundation::geom::Point::new(
            self.m11 * p.x + self.m21 * p.y + self.tx,
            self.m12 * p.x + self.m22 * p.y + self.ty,
        )
    }

    /// Map a viewport point back to the subtree; singular transforms cannot hit.
    pub fn inverse(self) -> Option<Self> {
        let determinant = self.determinant();
        if determinant == 0.0 || !determinant.is_finite() {
            return None;
        }
        let inverse = determinant.recip();
        let m11 = self.m22 * inverse;
        let m12 = -self.m12 * inverse;
        let m21 = -self.m21 * inverse;
        let m22 = self.m11 * inverse;
        let tx = -(m11 * self.tx + m21 * self.ty);
        let ty = -(m12 * self.tx + m22 * self.ty);
        (m11.is_finite()
            && m12.is_finite()
            && m21.is_finite()
            && m22.is_finite()
            && tx.is_finite()
            && ty.is_finite())
        .then_some(Self {
            m11,
            m12,
            m21,
            m22,
            tx,
            ty,
        })
    }

    /// The axis-aligned box around the transformed corners.
    pub fn apply_rect(self, r: Rect) -> Rect {
        let corners = self.apply_corners_of(r);
        let min_x = corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
        let min_y = corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let max_x = corners
            .iter()
            .map(|p| p.x)
            .fold(f32::NEG_INFINITY, f32::max);
        let max_y = corners
            .iter()
            .map(|p| p.y)
            .fold(f32::NEG_INFINITY, f32::max);
        Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }

    fn apply_corners_of(self, r: Rect) -> [crate::foundation::geom::Point; 4] {
        [
            self.apply_point(crate::foundation::geom::Point::new(r.min_x(), r.min_y())),
            self.apply_point(crate::foundation::geom::Point::new(r.max_x(), r.min_y())),
            self.apply_point(crate::foundation::geom::Point::new(r.max_x(), r.max_y())),
            self.apply_point(crate::foundation::geom::Point::new(r.min_x(), r.max_y())),
        ]
    }

    pub fn apply_corners(
        self,
        c: crate::foundation::geom::Corners,
    ) -> crate::foundation::geom::Corners {
        let scale = self.mean_scale();
        crate::foundation::geom::Corners {
            tl: c.tl * scale,
            tr: c.tr * scale,
            br: c.br * scale,
            bl: c.bl * scale,
            shape: c.shape,
        }
    }

    /// Compose: `self` wraps `inner`, so the inner transform happens first.
    pub fn then(self, inner: Self) -> Self {
        Self {
            m11: self.m11 * inner.m11 + self.m21 * inner.m12,
            m12: self.m12 * inner.m11 + self.m22 * inner.m12,
            m21: self.m11 * inner.m21 + self.m21 * inner.m22,
            m22: self.m12 * inner.m21 + self.m22 * inner.m22,
            tx: self.m11 * inner.tx + self.m21 * inner.ty + self.tx,
            ty: self.m12 * inner.tx + self.m22 * inner.ty + self.ty,
        }
    }
}

/// One run of text.
///
/// The block and its layout are shared with the tree that declared them, so they are reached
/// through `Arc`: a draw list is the frame contract, and a presenter may draw it on a thread
/// of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPrim {
    pub decorations: std::sync::Arc<[crate::text::TextDecoration]>,
    /// Styled runs plus paragraph properties; rich text adds runs here.
    pub block: std::sync::Arc<crate::text::TextBlock>,
    pub origin: crate::foundation::geom::Point,
    /// Wrap width in logical units; `f32::INFINITY` means one line.
    pub max_width: f32,
    /// The lines layout wrapped this block into; `None` makes the painter wrap it itself.
    pub layout: Option<std::sync::Arc<crate::text::InlineLayout>>,
    /// The node's own box height; `0.0` when the caller does not know it.
    ///
    /// A symbol is centred by its ink inside this box; text ignores it.
    pub height: f32,
    /// Ink this text is drawn in; the component picks the role, the type ramp never does.
    pub ink: Color,
    /// Draw the insertion caret at this byte offset.
    pub caret: Option<Caret>,
    /// Selected bytes and how this style draws them; `None` when nothing is selected.
    pub selection: Option<crate::render::selection::SelectionPrim>,
    /// Bytes the input method is composing; drawn with an underline.
    pub composing: Option<std::ops::Range<usize>>,
    /// The affine in force where this run was pushed; shaping happens first, then this applies.
    ///
    /// It sits here because glyphs exist only after shaping, which happens after painting.
    pub zoom: Option<Transform>,
    /// The static part of that scale — a declared paint scale, not a presence animation.
    ///
    /// Glyphs are rasterized at this, so a zoomed card is as sharp as text laid out that
    /// large, while a presence animation still stretches its glyphs instead of rasterizing a
    /// new size on every frame of the tween.
    pub shape_scale: f32,
}

impl From<&TextPrim> for crate::text::TextGeometry {
    fn from(text: &TextPrim) -> Self {
        text.geometry()
    }
}

impl TextPrim {
    pub fn geometry(&self) -> crate::text::TextGeometry {
        crate::text::TextGeometry {
            block: self.block.clone(),
            origin: self.origin,
            max_width: self.max_width,
            layout: self.layout.clone(),
            height: self.height,
        }
    }
    /// Equality of what shaping depends on, with a pointer fast path: a frame that rebuilt
    /// nothing hands over the same paragraph, and comparing its runs byte by byte is the
    /// cost this sharing exists to save.
    ///
    /// `zoom` is deliberately not compared: it is applied to the resolved glyphs after
    /// shaping, so a transform transition must not rebuild the shape cache every frame.
    pub fn same_as(&self, other: &Self) -> bool {
        (std::sync::Arc::ptr_eq(&self.block, &other.block) || self.block == other.block)
            && (std::sync::Arc::ptr_eq(&self.decorations, &other.decorations)
                || self.decorations == other.decorations)
            && self.origin == other.origin
            && self.max_width == other.max_width
            && match (&self.layout, &other.layout) {
                (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b) || a == b,
                (a, b) => a == b,
            }
            && self.height == other.height
            && self.ink == other.ink
            && self.caret == other.caret
            && self.selection == other.selection
            && self.composing == other.composing
            && self.shape_scale == other.shape_scale
    }
}

/// A laid-out formula, waiting for the text pass to rasterize its glyphs.
#[derive(Clone, Debug, PartialEq)]
pub struct MathPrim {
    pub formula: std::sync::Arc<crate::text::formula::Formula>,
    /// The face the formula's glyph ids belong to; another face would draw other glyphs.
    pub family: std::sync::Arc<str>,
    /// Top-left of the formula's box, so its baseline sits at `origin.y + formula.ascent`.
    pub origin: crate::foundation::geom::Point,
    /// Ink for items that carry no colour of their own.
    pub ink: Color,
    /// The affine in force where this was pushed; applied when glyphs are rasterized.
    pub zoom: Option<Transform>,
    /// The static part of that scale; glyphs are rasterized at it. See `TextPrim`.
    pub shape_scale: f32,
}

/// A text input's insertion caret: where it sits and what colour it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caret {
    pub offset: usize,
    pub affinity: crate::render::selection::TextAffinity,
    pub color: Color,
}

/// Which atlas a glyph primitive samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlyphKind {
    /// One coverage byte per pixel, tinted by `GlyphPrim::color`.
    #[default]
    Coverage,
    /// Premultiplied RGBA per pixel, used as-is; `color` only scales alpha.
    Color,
}

/// One pre-rasterized glyph blitted from an atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphPrim {
    /// Destination rect on screen.
    pub rect: Rect,
    /// Atlas slot origin and size.
    pub atlas: Rect,
    /// Linear multiplier applied to coverage or alpha (0..=1).
    pub alpha: f32,
    pub color: Color,
    /// Whether `atlas` indexes the coverage atlas or the colour atlas.
    pub kind: GlyphKind,
}

/// One RGBA8 texture drawn into a rounded rect, sampling a source sub-rect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImagePrim {
    /// Destination in logical units.
    pub rect: Rect,
    pub corners: Corners,
    /// Index into `DrawList::images`.
    pub texture: u32,
    /// Source rect in texture pixels, already resolved by the node's fit.
    pub src: Rect,
}

/// Which side of a surface's edge a shadow occupies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowSide {
    /// Beyond the edge: CSS's outer box-shadow. The surface stays clear of its own cast.
    Outer,
    /// Within the edge: CSS's inset box-shadow.
    Inset,
}

/// The surface whose edge bounds a shadow, so it never paints through the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowBound {
    /// The fixed surface edge; spread changes the caster's radii separately.
    pub rect: Rect,
    pub corners: Corners,
    pub side: ShadowSide,
}

fn shadow_corners(corners: Corners, spread: f32) -> Corners {
    let radius = |radius: f32| {
        if radius <= 0.0 {
            return 0.0;
        }
        let adjustment = if spread > 0.0 && radius < spread {
            let ratio = radius / spread;
            spread * (1.0 - (1.0 - ratio).powi(3))
        } else {
            spread
        };
        (radius + adjustment).max(0.0)
    };
    Corners {
        tl: radius(corners.tl),
        tr: radius(corners.tr),
        br: radius(corners.br),
        bl: radius(corners.bl),
        ..corners
    }
}

/// A soft shadow under a rounded rect. The falloff is analytic, so there is no blur pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowPrim {
    /// The shape being shadowed; the shadow extends `blur` beyond it.
    pub rect: Rect,
    pub corners: Corners,
    /// Colour and peak alpha.
    pub colour: Color,
    /// Falloff width in logical units: the shadow fades over roughly `2 * blur`.
    pub blur: f32,
    /// Horizontal offset; positive moves the cast right.
    pub dx: f32,
    /// Vertical offset; WinUI's elevation shadows sit slightly below their surface.
    pub dy: f32,
    /// Depth of the casting band, in logical units; 0 shadows the whole shape.
    pub ring: f32,
    /// The surface edge that stops the cast. `None` casts freely, as the glass rim does.
    pub bound: Option<ShadowBound>,
}

/// The area a shadow cast inside `rect` can paint: the shader's own quad extent.
fn shadow_painted(rect: Rect, blur: f32, dx: f32, dy: f32, ring: f32) -> Rect {
    rect.inflate(ring * 0.5 + blur * 1.5 + dx.abs().max(dy.abs()))
}

impl ShadowPrim {
    /// The area this shadow can paint, for damage and clipping.
    pub fn painted(&self) -> Rect {
        let area = match self.bound {
            Some(bound) => self.rect.union(bound.rect),
            None => self.rect,
        };
        shadow_painted(area, self.blur, self.dx, self.dy, self.ring)
    }
}

/// How a sampler reads between texel centres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sampling {
    /// Blend the neighbouring texels: the right choice whenever the destination is smaller
    /// than the source, where picking one texel would alias.
    #[default]
    Smooth,
    /// Take the nearest texel: an enlarged picture shows its own blocks instead of a blur.
    Pixelated,
}

/// A picture's identity: pixels on the CPU, or a canvas the frame paints into a target.
///
/// The engine never reads a canvas back: a renderer resolves the id to the target it owns,
/// so the content crosses neither the bus nor a copy.
#[derive(Clone, Debug)]
pub enum ImageSource {
    /// Straight alpha, row-major, packed as `colour.storage` says. This `Arc` is the
    /// picture's identity: keep it while the pixels are unchanged, hand over a new one when
    /// they change.
    Pixels(std::sync::Arc<Vec<u8>>),
    /// A target declared by a [`Canvas`] this frame; the drawing node names it like a
    /// texture, and the renderer samples it with the node's `Sampling`.
    Canvas(CanvasId),
    /// An immutable, premultiplied sRGB image owned outside the renderer.
    External(std::sync::Arc<dyn ExternalImage>),
}

/// Platform backends recognize their own resource; portable drawing never opens handles.
/// A new frame requires a new allocation, retained until the last draw releases it.
pub trait ExternalImage: std::any::Any + std::fmt::Debug + Send + Sync {
    fn as_any(&self) -> &dyn std::any::Any;
}

impl ImageSource {
    /// Identity remains unique while a frame or renderer retains this source.
    pub fn picture_id(&self) -> usize {
        match self {
            ImageSource::Pixels(data) => data.as_ptr() as usize,
            ImageSource::Canvas(_) => 0,
            ImageSource::External(image) => std::sync::Arc::as_ptr(image) as *const () as usize,
        }
    }
}

/// A canvas's stable identity, so its target survives frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CanvasId(pub u64);

/// A render target painted from primitives in its own pixels.
///
/// A canvas is not a subtree: it has no layout, no hit index and no events. The app draws
/// it at its content's resolution and the engine repaints it only when `version` or `size`
/// changes, so a zoom or a pan costs one textured quad.
#[derive(Clone, Debug)]
pub struct Canvas {
    pub id: CanvasId,
    pub size: (u32, u32),
    /// The app's content revision, bumped by the edit that changes the picture. Style
    /// changes count: a restyle moves no bounds but changes the pixels.
    pub version: u64,
    pub list: DrawList,
}

/// One texture the frame refers to. `id` is stable across frames so a renderer can cache.
#[derive(Clone, Debug)]
pub struct ImageEntry {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// The picture itself, pixels or a canvas.
    pub source: ImageSource,
    /// What the pixels mean. A renderer converts for the domain it draws in and caches the
    /// result; the pixels themselves are never rewritten.
    pub colour: crate::foundation::colour::ContentColour,
    /// How this drawing reads the texels; a texture cache keys on it, because one file drawn
    /// both ways needs two GPU textures.
    pub sampling: Sampling,
}

impl ImageEntry {
    /// The pixel buffer, when this entry holds pixels rather than a canvas.
    pub fn pixels(&self) -> Option<&std::sync::Arc<Vec<u8>>> {
        match &self.source {
            ImageSource::Pixels(data) => Some(data),
            ImageSource::Canvas(_) | ImageSource::External(_) => None,
        }
    }

    /// Identity of the picture for damage hashing: where the buffer lives, which changes
    /// when the app hands over new pixels behind the same id. A canvas answers 0; its
    /// version is hashed instead.
    pub fn picture_id(&self) -> usize {
        self.source.picture_id()
    }

    /// The same entry read with `sampling`, for the slot a drawing node declares.
    pub fn sampled(&self, sampling: Sampling) -> Self {
        Self {
            sampling,
            ..self.clone()
        }
    }
}

/// Primitive kinds, ordered so that `PrimKind as usize` indexes the bank array.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum PrimKind {
    Rect = 0,
    Text = 1,
    Glyph = 2,
    Image = 3,
    Shadow = 4,
    Sector = 5,
    Math = 6,
    Line = 7,
    Ellipse = 8,
}

impl PrimKind {
    pub const COUNT: usize = 9;

    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Why a datum is in the list, and where it lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimRef {
    pub kind: PrimKind,
    pub index: u32,
}

/// One entry in the paint-order log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    /// Draw the referenced primitive.
    Prim(PrimRef),
    /// Push a clip rect (index into `clips`).
    PushClip(u32),
    /// Pop the innermost clip.
    PopClip,
    /// Push an offscreen layer (index into `layers`).
    PushLayer(u32),
    /// Pop the innermost layer.
    PopLayer,
    /// Blur whatever is already painted inside a rect (index into `backdrops`).
    Backdrop(u32),
}

/// WinUI acrylic: a luminosity wash, a colour-blended tint, then a grain layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Acrylic {
    /// Tint colour; `a` is `TintOpacity` times the tint-opacity modifier.
    pub tint: Color,
    /// Luminosity colour; `a` is `TintLuminosityOpacity`.
    pub luminosity: Color,
    /// Grain layer opacity; the reference tiles a 2% noise image here.
    pub noise: f32,
    /// The opaque paint used where no backdrop can be sampled: a surface of the window's
    /// own has nothing behind it, and WinUI's acrylic names a stand-in for exactly that.
    pub fallback: Color,
}

/// What glass does to its capture before any colour: a neutral luminance transfer plus a
/// chroma scale. Apple's regular glass lifts luminance toward white and keeps the hue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassBody {
    /// Share of the way the luminance moves toward `pole`.
    pub mix: f32,
    /// The luminance `mix` heads toward.
    pub pole: f32,
    /// Chroma scale about that luminance; `1` keeps the backdrop's saturation.
    pub chroma: f32,
    /// Strength of the dark appearance's shadow-lifting tone curve, `0..=1.5`.
    pub tone: f32,
}

impl GlassBody {
    /// No body: the capture reaches the eye untouched.
    pub const CLEAR: Self = Self {
        mix: 0.0,
        pole: 1.0,
        chroma: 1.0,
        tone: 0.0,
    };
}

/// LiquidGlassKit's glass material (`LiquidGlassView.swift:56-78`): the backdrop is captured
/// at the material's own density, the rim bends by a thin prism, then Fresnel and glare.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidGlass {
    /// The neutral body; it carries no hue, so an untinted pane never casts one.
    pub body: GlassBody,
    /// A semantic brand colour laid over the body, at `a`; transparent means untinted.
    pub tint: Color,
    /// `refractiveIndex`: how hard the rim's thin prism bends.
    pub refractive_index: f32,
    /// `glassThickness` in dp: how deep the rim bend reaches.
    pub thickness: f32,
    /// `backgroundTextureSizeCoefficient`: how much wider than the node the capture is.
    pub capture_size: f32,
    /// `backgroundTextureScaleCoefficient`: capture density against the node's device size.
    pub capture_scale: f32,
    /// Content scale under the glass: `1` shows 1:1, `0.75` shows a wider field (shrinks).
    pub magnification: f32,
    /// How far the backdrop is blurred before it is captured, in dp; `0` keeps it sharp.
    pub frost: f32,
    /// `dispersionStrength`: per-channel prism split, scaled by 0.02 in the shader.
    pub dispersion: f32,
    /// `fresnelIntensity`: how much the grazing angle lifts the rim, `0..=1`.
    pub fresnel_intensity: f32,
    /// `fresnelDistanceRange` in dp: how far from the edge Fresnel builds.
    pub fresnel_distance: f32,
    /// `fresnelEdgeSharpness`: power of the Fresnel falloff.
    pub fresnel_sharpness: f32,
    /// `glareIntensity`: strength of the specular streak.
    pub glare_intensity: f32,
    /// `glareDistanceRange` in dp: how far the streak reaches inward.
    pub glare_distance: f32,
    /// `glareEdgeSharpness`: power of the streak's falloff.
    pub glare_sharpness: f32,
    /// `glareAngleConvergence`: focuses the streak toward the light axis, `0..=π`.
    pub glare_convergence: f32,
    /// `glareOppositeSideBias`: `>1` amplifies the far-side highlight.
    pub glare_bias: f32,
    /// `glareDirectionOffset` in radians: tilts the streak's asymmetry.
    pub glare_offset: f32,
    /// Extra shapes fused with the node's own rect, which is always shape zero.
    pub blend: [BlendShape; BLEND_SHAPES],
    /// How many entries of `blend` are live; `0` shades the node's rect alone.
    pub blend_count: u8,
    /// The smooth-union radius in logical px: how far a neck reaches between shapes.
    pub blend_k: f32,
}

/// How many extra shapes one glass surface may fuse with.
pub const BLEND_SHAPES: usize = 4;

/// One member of a blend group, in the node's own logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlendShape {
    pub rect: Rect,
    pub corners: Corners,
}

impl BlendShape {
    /// A shape that contributes nothing; the slot's default.
    pub const NONE: Self = Self {
        rect: Rect::new(0.0, 0.0, 0.0, 0.0),
        corners: Corners::ZERO,
    };
}

/// How a blurred backdrop is shaded before it is written back over the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackdropMaterial {
    /// Plain blit of the blurred pixels; the node's own translucent fill supplies the tint.
    Plain,
    Acrylic(Acrylic),
    LiquidGlass(LiquidGlass),
    /// Dim what is behind: the frame read here, written back darker.
    Scrim(Scrim),
}

/// What a scrim hides, and how much of it: light is clamped at the destination's peak first,
/// because past that peak a display shows the peak whatever the frame holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrim {
    /// The fraction of the light it hides: `0` changes nothing, `1` leaves black.
    pub opacity: f32,
    /// A rect inside the node that stays lit, in the node's own space; empty for none. One
    /// scrim with a hole rather than halves that meet: those would dim their edge twice.
    pub hole: Rect,
}

impl BackdropMaterial {
    /// The material that leaves the blur untouched.
    pub const PLAIN: Self = Self::Plain;

    /// What to paint where the backdrop cannot be sampled, if the material names anything.
    ///
    /// A panel lives on a surface of its own, so the parent's pixels are not behind it; the
    /// acrylic's stand-in is what WinUI itself draws in that case. Glass names no stand-in:
    /// it is defined over content, so a glass panel keeps its declared fill and nothing more.
    pub fn fallback(&self) -> Option<Color> {
        match self {
            Self::Plain | Self::LiquidGlass(_) | Self::Scrim(_) => None,
            Self::Acrylic(acrylic) => Some(acrylic.fallback),
        }
    }
}

/// A backdrop blur recorded by `Op::Backdrop`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropEntry {
    /// The node that declared the frost; damage is diffed by it, as primitives are.
    pub owner: NodeId,
    /// The shape whose backdrop is read; its corners belong to this box.
    pub rect: Rect,
    /// The clip the box is cut by, in visual space: the frost is cut the same way.
    pub clip: Rect,
    pub corners: Corners,
    pub radius: u32,
    pub sigma: f32,
    /// How the blurred result is shaded; `PLAIN` keeps the tinted blur.
    pub material: BackdropMaterial,
}

/// A clip region recorded by `Op::PushClip`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipEntry {
    pub rect: Rect,
    /// Corner shape of the clip; `Corners::ZERO` means a plain rectangle.
    pub corners: Corners,
    /// The uncut box the corners belong to; equals `rect` unless an outer clip cut it.
    pub shape: Rect,
}

impl ClipEntry {
    pub fn rect(rect: Rect) -> Self {
        Self {
            rect,
            corners: Corners::ZERO,
            shape: rect,
        }
    }
}

/// A layer recorded by `Op::PushLayer`.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerEntry {
    pub bounds: Rect,
    /// Applied in order to the layer's pixels before compositing; empty means none.
    pub effects: Vec<crate::render::effect::Effect>,
    pub radius: Corners,
    /// When set, the target outlives the frame under this key and is reused while nothing
    /// inside the layer changes; `None` renders the layer afresh every frame.
    pub cache_key: Option<u64>,
}

impl LayerEntry {
    /// Uniform fade when the chain is exactly one opacity matrix.
    pub fn opacity(&self) -> Option<f32> {
        match self.effects.as_slice() {
            [] => Some(1.0),
            [e] if e.kernel.is_identity() => e.color.as_opacity(),
            _ => None,
        }
    }
}

/// Typed primitive banks.
#[derive(Clone, Default, Debug)]
pub struct Primitives {
    pub rects: Vec<RectPrim>,
    pub texts: Vec<TextPrim>,
    pub glyphs: Vec<GlyphPrim>,
    pub images: Vec<ImagePrim>,
    pub shadows: Vec<ShadowPrim>,
    pub sectors: Vec<SectorPrim>,
    pub maths: Vec<MathPrim>,
    pub lines: Vec<LinePrim>,
    pub ellipses: Vec<EllipsePrim>,
}

impl Primitives {
    pub fn len_of(&self, kind: PrimKind) -> usize {
        match kind {
            PrimKind::Rect => self.rects.len(),
            PrimKind::Text => self.texts.len(),
            PrimKind::Glyph => self.glyphs.len(),
            PrimKind::Image => self.images.len(),
            PrimKind::Shadow => self.shadows.len(),
            PrimKind::Sector => self.sectors.len(),
            PrimKind::Math => self.maths.len(),
            PrimKind::Line => self.lines.len(),
            PrimKind::Ellipse => self.ellipses.len(),
        }
    }
}

/// A contiguous run of same-kind primitives under one clip, one layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub kind: PrimKind,
    /// Range into the typed bank.
    pub range: core::ops::Range<u32>,
    /// Clip in force for this batch (`None` = unlimited).
    pub clip: Option<ClipEntry>,
    /// Layer chain from outermost to innermost; empty means the root target.
    pub layers: Vec<u32>,
    /// Backdrop generation; a batch never spans two different values.
    pub epoch: u32,
    /// Union of the prims' bounds: a backend may skip a batch that misses the redraw band.
    pub bounds: Option<Rect>,
}

/// The per-frame draw list.
///
/// `Clone` exists for a presenter that draws on a thread of its own: the loop hands over a
/// copy and keeps building while the renderer works.
#[derive(Clone, Debug)]
pub struct DrawList {
    /// Explicit editable paragraph indices; other owned text is presentation only.
    pub editing_texts: crate::foundation::collections::FastMap<NodeId, u32>,
    pub ops: Vec<Op>,
    pub prims: Primitives,
    pub clips: Vec<ClipEntry>,
    pub layers: Vec<LayerEntry>,
    pub backdrops: Vec<BackdropEntry>,
    /// Textures this frame samples, indexed by `ImagePrim::texture`.
    pub images: Vec<ImageEntry>,
    /// Owning node per primitive, for per-node damage diffing.
    pub owners: Owners,
    /// Non-baked affines, parallel to `Primitives`.
    pub places: PrimPlaces,
    /// Canvas size, for batching decisions.
    pub canvas: Rect,
    /// Clip in force for pushes right now, intersected down the stack and already transformed.
    ///
    /// Paint reads it to drop a primitive no clip can show; the text pass derives the same
    /// stack from the ops, because it culls after the list is built.
    clip_now: Option<Rect>,
    /// What `clip_now` held before each push, restored on pop.
    clip_before: Vec<Option<Rect>>,
    /// Indices of the clips currently on the stack, innermost last.
    clip_active: Vec<u32>,
    /// Scale applied to every primitive pushed from now on; `None` paints as laid out.
    ///
    /// The painter sets it for the span of one subtree, so a subtree that scales is scaled
    /// whole — shapes, clips, layers and glyphs alike — without touching layout.
    pub transform: Option<Transform>,
    /// The part of that scale the app declared rather than an animation, for glyph shaping.
    ///
    /// Text is rasterized at the static scale so a zoomed card is sharp; a presence tween
    /// only stretches the shaped glyphs, which keeps the atlas from filling with one raster
    /// per frame of the animation.
    pub shape_scale: f32,
}

/// Per-kind ownership tables, parallel to `Primitives`.
#[derive(Clone, Default, Debug)]
pub struct Owners {
    pub rects: Vec<NodeId>,
    pub texts: Vec<NodeId>,
    pub glyphs: Vec<NodeId>,
    pub images: Vec<NodeId>,
    pub shadows: Vec<NodeId>,
    pub sectors: Vec<NodeId>,
    pub maths: Vec<NodeId>,
    pub lines: Vec<NodeId>,
    pub ellipses: Vec<NodeId>,
}

impl Owners {
    pub fn push(&mut self, kind: PrimKind, node: NodeId) {
        match kind {
            PrimKind::Rect => self.rects.push(node),
            PrimKind::Text => self.texts.push(node),
            PrimKind::Glyph => self.glyphs.push(node),
            PrimKind::Image => self.images.push(node),
            PrimKind::Shadow => self.shadows.push(node),
            PrimKind::Sector => self.sectors.push(node),
            PrimKind::Math => self.maths.push(node),
            PrimKind::Line => self.lines.push(node),
            PrimKind::Ellipse => self.ellipses.push(node),
        }
    }

    pub fn of(&self, kind: PrimKind, index: usize) -> Option<NodeId> {
        match kind {
            PrimKind::Rect => self.rects.get(index).copied(),
            PrimKind::Text => self.texts.get(index).copied(),
            PrimKind::Glyph => self.glyphs.get(index).copied(),
            PrimKind::Image => self.images.get(index).copied(),
            PrimKind::Shadow => self.shadows.get(index).copied(),
            PrimKind::Sector => self.sectors.get(index).copied(),
            PrimKind::Math => self.maths.get(index).copied(),
            PrimKind::Line => self.lines.get(index).copied(),
            PrimKind::Ellipse => self.ellipses.get(index).copied(),
        }
    }
}

/// Per-kind transform tables, parallel to `Primitives`.
///
/// A primitive whose transform is a translation plus a uniform scale is baked
/// into its geometry and keeps `None` here; a rotation, a non-uniform scale or
/// a skew leaves the geometry in its own space and hands the affine to the
/// rasteriser instead.
#[derive(Clone, Default, Debug)]
pub struct PrimPlaces {
    pub rects: Vec<Option<Transform>>,
    pub texts: Vec<Option<Transform>>,
    pub glyphs: Vec<Option<Transform>>,
    pub images: Vec<Option<Transform>>,
    pub shadows: Vec<Option<Transform>>,
    pub sectors: Vec<Option<Transform>>,
    pub maths: Vec<Option<Transform>>,
    pub lines: Vec<Option<Transform>>,
    pub ellipses: Vec<Option<Transform>>,
}

impl PrimPlaces {
    pub fn push(&mut self, kind: PrimKind, place: Option<Transform>) {
        match kind {
            PrimKind::Rect => self.rects.push(place),
            PrimKind::Text => self.texts.push(place),
            PrimKind::Glyph => self.glyphs.push(place),
            PrimKind::Image => self.images.push(place),
            PrimKind::Shadow => self.shadows.push(place),
            PrimKind::Sector => self.sectors.push(place),
            PrimKind::Math => self.maths.push(place),
            PrimKind::Line => self.lines.push(place),
            PrimKind::Ellipse => self.ellipses.push(place),
        }
    }

    pub fn get(&self, kind: PrimKind, index: usize) -> Option<Transform> {
        match kind {
            PrimKind::Rect => self.rects.get(index).copied().flatten(),
            PrimKind::Text => self.texts.get(index).copied().flatten(),
            PrimKind::Glyph => self.glyphs.get(index).copied().flatten(),
            PrimKind::Image => self.images.get(index).copied().flatten(),
            PrimKind::Shadow => self.shadows.get(index).copied().flatten(),
            PrimKind::Sector => self.sectors.get(index).copied().flatten(),
            PrimKind::Math => self.maths.get(index).copied().flatten(),
            PrimKind::Line => self.lines.get(index).copied().flatten(),
            PrimKind::Ellipse => self.ellipses.get(index).copied().flatten(),
        }
    }

    fn clear(&mut self) {
        self.rects.clear();
        self.texts.clear();
        self.glyphs.clear();
        self.images.clear();
        self.shadows.clear();
        self.sectors.clear();
        self.maths.clear();
        self.lines.clear();
        self.ellipses.clear();
    }
}

/// How the current transform reaches a primitive.
#[derive(Clone, Copy)]
enum Placement {
    /// Axis-aligned; already applied to the primitive's geometry.
    Bake(Transform),
    /// Any other affine; travels with the primitive to the rasteriser.
    Matrix(Transform),
}

impl Placement {
    fn matrix(self) -> Option<Transform> {
        match self {
            Self::Bake(_) => None,
            Self::Matrix(t) => Some(t),
        }
    }
}

impl Default for DrawList {
    fn default() -> Self {
        Self {
            editing_texts: Default::default(),
            ops: Vec::new(),
            prims: Primitives::default(),
            clips: Vec::new(),
            layers: Vec::new(),
            backdrops: Vec::new(),
            images: Vec::new(),
            owners: Owners::default(),
            places: PrimPlaces::default(),
            canvas: Rect::ZERO,
            clip_now: None,
            clip_before: Vec::new(),
            clip_active: Vec::new(),
            transform: None,
            // A list that scales nothing shapes text at the surface scale alone.
            shape_scale: 1.0,
        }
    }
}

impl DrawList {
    pub fn new(canvas: Rect) -> Self {
        Self {
            canvas,
            ..Default::default()
        }
    }

    /// The owner a canvas's primitives carry.
    ///
    /// A canvas has no node: nothing hit-tests its content, and its damage comes from the
    /// version that painted it. Every push still names an owner, so canvas content names
    /// this one.
    pub fn canvas_owner() -> crate::foundation::id::NodeId {
        // A slot the arena never hands out, so a stray lookup cannot land on the root.
        crate::foundation::id::NodeId::from_raw(u32::MAX, u32::MAX)
    }

    pub fn clear(&mut self) {
        self.editing_texts.clear();
        self.clip_now = None;
        self.clip_before.clear();
        self.clip_active.clear();
        self.ops.clear();
        self.prims.rects.clear();
        self.prims.texts.clear();
        self.prims.glyphs.clear();
        self.prims.images.clear();
        self.prims.shadows.clear();
        self.prims.sectors.clear();
        self.prims.maths.clear();
        self.prims.lines.clear();
        self.prims.ellipses.clear();
        self.clips.clear();
        self.layers.clear();
        self.backdrops.clear();
        self.images.clear();
        self.owners.rects.clear();
        self.owners.texts.clear();
        self.owners.glyphs.clear();
        self.owners.images.clear();
        self.owners.shadows.clear();
        self.owners.sectors.clear();
        self.owners.maths.clear();
        self.owners.lines.clear();
        self.owners.ellipses.clear();
        self.places.clear();
    }

    /// The transform in force for pushes right now, when it would change anything.
    fn tf(&self) -> Option<Transform> {
        self.transform.filter(|t| !t.is_identity())
    }

    /// Whether the current transform can ride the geometry or must reach the rasteriser.
    fn placement(&self) -> Placement {
        match self.tf() {
            None => Placement::Bake(Transform::IDENTITY),
            Some(t) => match t.similarity_scale() {
                Some(_) => Placement::Bake(t),
                None => Placement::Matrix(t),
            },
        }
    }

    pub fn push_rect(&mut self, owner: NodeId, mut prim: RectPrim) -> u32 {
        let placement = self.placement();
        if let Placement::Bake(t) = placement {
            prim.rect = t.apply_rect(prim.rect);
            prim.radius = t.apply_corners(prim.radius);
            if let Some((_, width)) = prim.border.as_mut() {
                *width *= t.mean_scale();
            }
            let scale = t.mean_scale();
            prim.notch = prim.notch.map(|(a, b)| (a * scale, b * scale));
            if let Some(g) = prim.gradient.as_mut() {
                g.extent = g.extent.map(|len| len * scale);
            }
            if let Some(g) = prim.border_gradient.as_mut() {
                g.extent = g.extent.map(|len| len * scale);
            }
        }
        self.places.push(PrimKind::Rect, placement.matrix());
        let index = self.prims.rects.len() as u32;
        self.prims.rects.push(prim);
        self.owners.push(PrimKind::Rect, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Rect,
            index,
        }));
        index
    }

    /// Register a texture for this frame and return its index.
    pub fn push_image(&mut self, entry: ImageEntry) -> u32 {
        let index = self.images.len() as u32;
        self.images.push(entry);
        index
    }

    /// Add one stroked arc; its bounds ride along for damage and culling.
    pub fn push_sector(&mut self, owner: NodeId, mut prim: SectorPrim) -> u32 {
        let placement = self.placement();
        if let Placement::Bake(t) = placement {
            // The centre is relative to the bounds' origin, so it scales on its own.
            prim.bounds = t.apply_rect(prim.bounds);
            let scale = t.mean_scale();
            prim.sector.centre = prim.sector.centre * scale;
            prim.sector.radius *= scale;
            prim.sector.thickness *= scale;
        }
        self.places.push(PrimKind::Sector, placement.matrix());
        let index = self.prims.sectors.len() as u32;
        self.prims.sectors.push(prim);
        self.owners.push(PrimKind::Sector, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Sector,
            index,
        }));
        index
    }

    /// Add one ellipse; a paint-only transform scales its radii with it.
    pub fn push_ellipse(&mut self, owner: NodeId, mut prim: EllipsePrim) -> u32 {
        let placement = self.placement();
        if let Placement::Bake(t) = placement {
            prim.bounds = t.apply_rect(prim.bounds);
            let scale = t.mean_scale();
            prim.centre = prim.centre * scale;
            prim.radii = (prim.radii.0 * scale, prim.radii.1 * scale);
            prim.thickness *= scale;
        }
        self.places.push(PrimKind::Ellipse, placement.matrix());
        let index = self.prims.ellipses.len() as u32;
        self.prims.ellipses.push(prim);
        self.owners.push(PrimKind::Ellipse, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Ellipse,
            index,
        }));
        index
    }

    /// Add one stroked segment; its endpoints scale with the current transform.
    pub fn push_line(&mut self, owner: NodeId, mut prim: LinePrim) -> u32 {
        let placement = self.placement();
        if let Placement::Bake(t) = placement {
            prim.from = t.apply_point(prim.from);
            prim.to = t.apply_point(prim.to);
            prim.thickness *= t.mean_scale();
        }
        self.places.push(PrimKind::Line, placement.matrix());
        let index = self.prims.lines.len() as u32;
        self.prims.lines.push(prim);
        self.owners.push(PrimKind::Line, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Line,
            index,
        }));
        index
    }

    pub fn push_shadow(&mut self, owner: NodeId, mut prim: ShadowPrim) -> u32 {
        let placement = self.placement();
        if let Placement::Bake(t) = placement {
            prim.rect = t.apply_rect(prim.rect);
            prim.corners = t.apply_corners(prim.corners);
            let scale = t.mean_scale();
            prim.blur *= scale;
            prim.dx *= scale;
            prim.dy *= scale;
            prim.ring *= scale;
            if let Some(bound) = prim.bound.as_mut() {
                bound.rect = t.apply_rect(bound.rect);
                bound.corners = t.apply_corners(bound.corners);
            }
        }
        self.places.push(PrimKind::Shadow, placement.matrix());
        let index = self.prims.shadows.len() as u32;
        self.prims.shadows.push(prim);
        self.owners.push(PrimKind::Shadow, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Shadow,
            index,
        }));
        index
    }

    pub fn push_image_prim(&mut self, owner: NodeId, mut prim: ImagePrim) -> u32 {
        let placement = self.placement();
        if let Placement::Bake(t) = placement {
            prim.rect = t.apply_rect(prim.rect);
            prim.corners = t.apply_corners(prim.corners);
        }
        self.places.push(PrimKind::Image, placement.matrix());
        let index = self.prims.images.len() as u32;
        self.prims.images.push(prim);
        self.owners.push(PrimKind::Image, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Image,
            index,
        }));
        index
    }

    pub fn push_glyph(&mut self, owner: NodeId, mut prim: GlyphPrim) -> u32 {
        let placement = self.placement();
        if let Placement::Bake(t) = placement {
            // Scaling the destination quad scales the glyph; the atlas rect stays as it is.
            prim.rect = t.apply_rect(prim.rect);
        }
        self.places.push(PrimKind::Glyph, placement.matrix());
        let index = self.prims.glyphs.len() as u32;
        self.prims.glyphs.push(prim);
        self.owners.push(PrimKind::Glyph, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Glyph,
            index,
        }));
        index
    }

    pub fn push_text(&mut self, owner: NodeId, mut prim: TextPrim) -> u32 {
        // Glyphs do not exist yet, so the transform rides along and the pass applies it later.
        if let Some(t) = self.tf() {
            prim.zoom = Some(match prim.zoom {
                Some(inner) => t.then(inner),
                None => t,
            });
        }
        self.places.push(PrimKind::Text, None);
        prim.shape_scale *= self.shape_scale;
        let index = self.prims.texts.len() as u32;
        self.prims.texts.push(prim);
        self.owners.push(PrimKind::Text, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Text,
            index,
        }));
        index
    }

    pub fn push_math(&mut self, owner: NodeId, mut prim: MathPrim) -> u32 {
        // Glyphs exist only after the pass rasterizes the face, so the transform rides along.
        if let Some(t) = self.tf() {
            prim.zoom = Some(match prim.zoom {
                Some(inner) => t.then(inner),
                None => t,
            });
        }
        self.places.push(PrimKind::Math, None);
        prim.shape_scale *= self.shape_scale;
        let index = self.prims.maths.len() as u32;
        self.prims.maths.push(prim);
        self.owners.push(PrimKind::Math, owner);
        self.ops.push(Op::Prim(PrimRef {
            kind: PrimKind::Math,
            index,
        }));
        index
    }

    pub fn push_clip(&mut self, rect: Rect, corners: Corners) {
        self.push_clip_shaped(rect, corners, rect);
    }

    /// Push a clip whose corners belong to `shape`, an uncut box that an outer clip narrowed
    /// to `rect`: the cut edge stays square while the node's own corners stay round.
    pub fn push_clip_shaped(&mut self, rect: Rect, corners: Corners, shape: Rect) {
        let (rect, corners, shape) = match self.tf() {
            Some(t) => (
                t.apply_rect(rect),
                t.apply_corners(corners),
                t.apply_rect(shape),
            ),
            None => (rect, corners, shape),
        };
        self.clip_before.push(self.clip_now);
        self.clip_now = Some(match self.clip_now {
            Some(outer) => outer.intersection(rect).unwrap_or(Rect::ZERO),
            None => rect,
        });
        let index = self.clips.len() as u32;
        self.clips.push(ClipEntry {
            rect,
            corners,
            shape,
        });
        self.ops.push(Op::PushClip(index));
        self.clip_active.push(index);
    }

    pub fn pop_clip(&mut self) {
        self.clip_now = self.clip_before.pop().flatten();
        self.clip_active.pop();
        self.ops.push(Op::PopClip);
    }

    /// The clip in force for pushes right now; `None` while nothing has clipped.
    pub(crate) fn clip_now(&self) -> Option<Rect> {
        self.clip_now
    }

    /// The clip in surface coordinates for a native visual at this point in paint order.
    pub fn composition_clip(&self) -> Option<CompositionClip> {
        let rect = self.clip_now.unwrap_or(self.canvas);
        if rect.is_empty() {
            return Some(CompositionClip {
                rect,
                corners: Corners::ZERO,
            });
        }
        let corners = self
            .clip_active
            .last()
            .and_then(|index| self.clips.get(*index as usize))
            .filter(|clip| clip.rect == rect)
            .map_or(Corners::ZERO, |clip| clip.corners);
        Some(CompositionClip { rect, corners })
    }

    /// Push a layer that is rebuilt every frame; returns its index in `layers`.
    pub fn push_layer(
        &mut self,
        bounds: Rect,
        effects: Vec<crate::render::effect::Effect>,
        radius: Corners,
    ) -> u32 {
        self.push_layer_inner(bounds, effects, radius, None)
    }

    /// Push a layer whose target is cached across frames under `key`; returns its index.
    pub fn push_cached_layer(
        &mut self,
        key: u64,
        bounds: Rect,
        effects: Vec<crate::render::effect::Effect>,
        radius: Corners,
    ) -> u32 {
        self.push_layer_inner(bounds, effects, radius, Some(key))
    }

    fn push_layer_inner(
        &mut self,
        bounds: Rect,
        effects: Vec<crate::render::effect::Effect>,
        radius: Corners,
        cache_key: Option<u64>,
    ) -> u32 {
        // A scaled subtree's layer covers its scaled pixels, so its target scales too.
        let (bounds, radius) = match self.tf() {
            Some(t) => (t.apply_rect(bounds), t.apply_corners(radius)),
            None => (bounds, radius),
        };
        let index = self.layers.len() as u32;
        self.layers.push(LayerEntry {
            bounds,
            effects,
            radius,
            cache_key,
        });
        self.ops.push(Op::PushLayer(index));
        index
    }

    pub fn pop_layer(&mut self) {
        self.ops.push(Op::PopLayer);
    }

    pub fn push_backdrop(&mut self, mut entry: BackdropEntry) {
        if let Some(t) = self.tf() {
            entry.rect = t.apply_rect(entry.rect);
            entry.clip = t.apply_rect(entry.clip);
            entry.corners = t.apply_corners(entry.corners);
            let scale = t.mean_scale();
            entry.sigma *= scale;
            // A hole is node-relative, so the offset leaves it alone and the scale does not.
            if let BackdropMaterial::Scrim(s) = &mut entry.material {
                s.hole = Rect::new(
                    s.hole.origin.x * scale,
                    s.hole.origin.y * scale,
                    s.hole.size.w * scale,
                    s.hole.size.h * scale,
                );
            }
        }
        let index = self.backdrops.len() as u32;
        self.backdrops.push(entry);
        self.ops.push(Op::Backdrop(index));
    }

    /// Backdrops in paint order, paired with the epoch after which each must run.
    pub fn backdrop_order(&self) -> Vec<(u32, BackdropEntry)> {
        let mut out = Vec::new();
        let mut epoch = 0u32;
        for op in &self.ops {
            if let Op::Backdrop(i) = *op {
                epoch += 1;
                if let Some(e) = self.backdrops.get(i as usize) {
                    out.push((epoch, *e));
                }
            }
        }
        out
    }

    /// Rect a primitive occupies, for damage and culling.
    pub fn prim_bounds(&self, pr: PrimRef) -> Rect {
        let bounds = self.prim_bounds_local(pr);
        match self.places.get(pr.kind, pr.index as usize) {
            Some(place) => place.apply_rect(bounds),
            None => bounds,
        }
    }

    /// Rect a primitive occupies in its own space, before any affine is applied.
    pub fn prim_bounds_local(&self, pr: PrimRef) -> Rect {
        match pr.kind {
            PrimKind::Rect => self
                .prims
                .rects
                .get(pr.index as usize)
                .map(|p| p.rect)
                .unwrap_or(Rect::ZERO),
            PrimKind::Glyph => self
                .prims
                .glyphs
                .get(pr.index as usize)
                .map(|p| p.rect)
                .unwrap_or(Rect::ZERO),
            PrimKind::Image => self
                .prims
                .images
                .get(pr.index as usize)
                .map(|p| p.rect)
                .unwrap_or(Rect::ZERO),
            PrimKind::Shadow => self
                .prims
                .shadows
                .get(pr.index as usize)
                .map(|p| p.painted())
                .unwrap_or(Rect::ZERO),
            PrimKind::Sector => self
                .prims
                .sectors
                .get(pr.index as usize)
                .map(|p| p.bounds)
                .unwrap_or(Rect::ZERO),
            PrimKind::Math => self
                .prims
                .maths
                .get(pr.index as usize)
                .map(|p| Rect::new(p.origin.x, p.origin.y, p.formula.width, p.formula.height()))
                .unwrap_or(Rect::ZERO),
            PrimKind::Line => self
                .prims
                .lines
                .get(pr.index as usize)
                .map(LinePrim::bounds)
                .unwrap_or(Rect::ZERO),
            PrimKind::Ellipse => self
                .prims
                .ellipses
                .get(pr.index as usize)
                .map(|p| p.bounds)
                .unwrap_or(Rect::ZERO),
            PrimKind::Text => {
                let t = self.prims.texts.get(pr.index as usize);
                match t {
                    Some(t) => {
                        // Approximation: width unknown here, so report the origin and a
                        // generous box; text damage is refined by the owning node rect. The
                        // runs answer the length without building the span table, which a
                        // bounds query must not pay for on every text of a page.
                        let chars: usize =
                            t.block.runs.iter().map(|r| r.text.chars().count()).sum();
                        let size = t.block.runs.first().map_or(14.0, |r| r.style.size);
                        Rect::new(
                            t.origin.x,
                            t.origin.y,
                            (chars as f32 * size * 0.6).max(1.0),
                            size * 1.3,
                        )
                    }
                    None => Rect::ZERO,
                }
            }
        }
    }

    /// Group the order log into batches usable by a backend.
    ///
    /// A batch breaks when the kind, clip, or layer changes. Layers switch the
    /// render target, so primitives across them must never merge; this is why the
    /// plan is not a plain k-way merge of the typed banks.
    pub fn plan_batches(&self) -> Vec<Batch> {
        let mut out: Vec<Batch> = Vec::new();
        let mut clip_stack: Vec<ClipEntry> = Vec::new();
        let mut layer_stack: Vec<u32> = Vec::new();
        // A backdrop reads and rewrites the target, so nothing may batch across it.
        let mut backdrop_epoch = 0u32;

        for op in &self.ops {
            match *op {
                Op::PushClip(i) => {
                    if let Some(c) = self.clips.get(i as usize) {
                        clip_stack.push(*c);
                    }
                }
                Op::PopClip => {
                    clip_stack.pop();
                }
                Op::Backdrop(_) => backdrop_epoch += 1,
                Op::PushLayer(i) => layer_stack.push(i),
                Op::PopLayer => {
                    layer_stack.pop();
                }
                Op::Prim(pr) => {
                    // Rects intersect; the shape comes from the clip that still bounds the
                    // intersection, since a narrower square clip must not inherit outer curves.
                    let clip = clip_stack.split_first().map(|(first, rest)| {
                        let rect = rest.iter().fold(first.rect, |acc, c| {
                            acc.intersection(c.rect).unwrap_or(Rect::ZERO)
                        });
                        let shaped = clip_stack.iter().rev().find(|c| !c.corners.is_zero());
                        combined_clip(rect, shaped)
                    });
                    let layers = &layer_stack;
                    // Bounds are what the renderer culls by: narrower than the paint would
                    // drop that paint from every frame whose band misses the rest.
                    let bounds = self.prim_bounds(pr);
                    match out.last_mut() {
                        Some(last)
                            if last.kind == pr.kind
                                && last.clip == clip
                                && last.layers == *layers
                                && last.epoch == backdrop_epoch =>
                        {
                            last.range.end += 1;
                            last.bounds = Some(last.bounds.map_or(bounds, |u| u.union(bounds)));
                        }
                        _ => out.push(Batch {
                            kind: pr.kind,
                            range: pr.index..pr.index + 1,
                            clip,
                            layers: layers.clone(),
                            epoch: backdrop_epoch,
                            bounds: Some(bounds),
                        }),
                    }
                }
            }
        }
        out
    }
}

impl DrawList {
    /// The part of this list painted by `root` and its descendants, and the box it covers.
    ///
    /// Every primitive carries its owning node, so one node's painting can be taken out of
    /// a finished frame without asking the app to build again. Clips, layers and textures
    /// travel unchanged (the ops still index them the same way); only primitives of other
    /// nodes are left behind. Backdrops are left behind too: a frost reads the surface it
    /// sits on, and the surface this painting is taken out of is exactly what the caller is
    /// separating it from. This is what a drag image is made of: the element alone.
    pub fn subtree(
        &self,
        tree: &crate::tree::Tree,
        root: crate::foundation::id::NodeId,
    ) -> (DrawList, Rect) {
        self.subtree_where(|owner| tree.within(owner, root))
    }

    /// Extract owned primitives while preserving their clips, transforms and layers.
    #[doc(hidden)]
    pub fn subtree_where(&self, mut within: impl FnMut(NodeId) -> bool) -> (DrawList, Rect) {
        let mut out = DrawList::new(self.canvas);
        out.clips.clone_from(&self.clips);
        out.layers.clone_from(&self.layers);
        out.backdrops.clone_from(&self.backdrops);
        out.images.clone_from(&self.images);
        let mut bounds: Option<Rect> = None;
        // Ancestry is asked once per node rather than once per primitive: `within` walks a
        // path back to the root, and a frame can paint dozens of prims for one node.
        let mut inside: crate::foundation::collections::FastMap<
            crate::foundation::id::NodeId,
            bool,
        > = crate::foundation::collections::FastMap::default();
        for op in &self.ops {
            if matches!(op, Op::Backdrop(_)) {
                continue;
            }
            let Op::Prim(prim) = *op else {
                out.ops.push(*op);
                continue;
            };
            let index = prim.index as usize;
            let Some(owner) = self.owners.of(prim.kind, index) else {
                continue;
            };
            let member = *inside.entry(owner).or_insert_with(|| within(owner));
            if !member {
                continue;
            }
            out.transform = self.places.get(prim.kind, index);
            match prim.kind {
                PrimKind::Rect => {
                    out.push_rect(owner, self.prims.rects[index]);
                }
                PrimKind::Text => {
                    let pushed = out.push_text(owner, self.prims.texts[index].clone());
                    if self.editing_texts.get(&owner) == Some(&prim.index) {
                        out.editing_texts.insert(owner, pushed);
                    }
                }
                PrimKind::Glyph => {
                    out.push_glyph(owner, self.prims.glyphs[index]);
                }
                PrimKind::Image => {
                    out.push_image_prim(owner, self.prims.images[index]);
                }
                PrimKind::Shadow => {
                    out.push_shadow(owner, self.prims.shadows[index]);
                }
                PrimKind::Sector => {
                    out.push_sector(owner, self.prims.sectors[index]);
                }
                PrimKind::Math => {
                    out.push_math(owner, self.prims.maths[index].clone());
                }
                PrimKind::Line => {
                    out.push_line(owner, self.prims.lines[index]);
                }
                PrimKind::Ellipse => {
                    out.push_ellipse(owner, self.prims.ellipses[index]);
                }
            }
            out.transform = None;
            let painted = self.prim_bounds(prim);
            bounds = Some(bounds.map_or(painted, |union| union.union(painted)));
        }
        (out, bounds.unwrap_or(Rect::ZERO))
    }
}

/// Area a node affects, including ink margin.
pub fn node_ink_rect(rect: Rect, ink: Insets) -> Rect {
    ink.expand(rect)
}

/// Convenience for tests and examples.
pub fn prim_ref(kind: PrimKind, index: u32) -> PrimRef {
    PrimRef { kind, index }
}

/// Owner of the primitive with this id, if any (debug helper).
pub fn owner_of(list: &DrawList, id: Id) -> Option<NodeId> {
    let _ = (list, id);
    None
}

/// The clip one batch is drawn under: the stack's intersection, with a corner kept round
/// only where the innermost rounded clip still owns it.
///
/// A card scrolled halfway out of its viewport keeps the corners that are still visible and
/// squares the edge the viewport cut through. Falling back to a square everywhere would let a
/// child's square fill bleed past the card's visible curve.
fn combined_clip(rect: Rect, shaped: Option<&ClipEntry>) -> ClipEntry {
    let Some(s) = shaped else {
        return ClipEntry {
            rect,
            corners: Corners::ZERO,
            shape: rect,
        };
    };
    let keep = |own: bool, radius: f32| if own { radius } else { 0.0 };
    let corners = Corners {
        tl: keep(
            s.rect.min_x() == rect.min_x() && s.rect.min_y() == rect.min_y(),
            s.corners.tl,
        ),
        tr: keep(
            s.rect.max_x() == rect.max_x() && s.rect.min_y() == rect.min_y(),
            s.corners.tr,
        ),
        br: keep(
            s.rect.max_x() == rect.max_x() && s.rect.max_y() == rect.max_y(),
            s.corners.br,
        ),
        bl: keep(
            s.rect.min_x() == rect.min_x() && s.rect.max_y() == rect.max_y(),
            s.corners.bl,
        ),
        shape: s.corners.shape,
    };
    ClipEntry {
        rect,
        corners,
        shape: s.shape,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::id::NodeId;
    use crate::reactive::anim::AnimStore;
    use crate::render::images::ImageTable;
    use crate::tree::ImageFit;
    use crate::tree::element::div;
    use crate::tree::reconcile::Reconciler;
    use crate::{Keyed, ParentElement, Styled};
    use std::sync::Arc;

    fn nid(i: u32) -> NodeId {
        NodeId {
            index: i,
            generation: 0,
        }
    }

    fn rect_prim(w: f32) -> RectPrim {
        RectPrim {
            rect: Rect::new(0.0, 0.0, w, w),
            radius: Corners::ZERO,
            fill: Color::WHITE,
            gradient: None,
            border: None,
            border_gradient: None,
            notch: None,
        }
    }

    #[test]
    fn outgoing_siblings_prepare_images_in_their_generation_scope() {
        let mut animations = AnimStore::new();
        let mut cx = crate::Cx::new(&mut animations, 0, 100, 100, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        let build = |key| {
            div()
                .key(Id::str("parent"))
                .child(div().key(Id::str(key)).background_image(7, ImageFit::Fill))
        };
        reconciler.render(build("old"), &mut cx);
        let old = reconciler.paint_children(reconciler.root().unwrap())[0];
        reconciler.render(build("new"), &mut cx);
        let new = reconciler
            .node(reconciler.root().unwrap())
            .unwrap()
            .children[0];

        let image = |value| ImageEntry {
            id: 7,
            width: 1,
            height: 1,
            source: ImageSource::Pixels(Arc::new(vec![value; 4])),
            colour: crate::foundation::colour::ContentColour::SDR,
            sampling: Sampling::Smooth,
        };
        let mut images = ImageTable::default();
        images.register(image(1));
        images.register_outgoing_for_frame(old, image(2), 0);
        let viewport = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut list = DrawList::new(viewport);
        paint_reconciler_with_images(&mut list, &reconciler, viewport, &mut images);

        assert_eq!(list.owners.images.as_slice(), &[new, old]);
        assert_eq!(list.images.len(), 2);
        assert_eq!(list.images[0].pixels().unwrap().as_slice(), &[1; 4]);
        assert_eq!(list.images[1].pixels().unwrap().as_slice(), &[2; 4]);
        assert_ne!(list.prims.images[0].texture, list.prims.images[1].texture);
    }

    #[test]
    fn a_rounded_clip_keeps_the_corners_a_square_clip_did_not_cut() {
        // A card scrolled halfway out of its viewport: the cut edge is straight and the
        // corners still on screen stay round. A square everywhere would let a child's fill
        // bleed past the card's visible curve.
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 200.0, 200.0));
        list.push_clip(Rect::new(0.0, 20.0, 200.0, 200.0), Corners::ZERO);
        list.push_clip(Rect::new(0.0, 0.0, 100.0, 100.0), Corners::all(12.0));
        list.push_rect(nid(0), rect_prim(20.0));
        list.pop_clip();
        list.pop_clip();
        let clip = list.plan_batches()[0].clip.expect("a clip is in force");
        assert_eq!(clip.rect, Rect::new(0.0, 20.0, 100.0, 80.0));
        assert_eq!(
            (clip.corners.tl, clip.corners.tr),
            (0.0, 0.0),
            "the edge the viewport cut through is straight"
        );
        assert_eq!(
            (clip.corners.bl, clip.corners.br),
            (12.0, 12.0),
            "the corners still on screen keep the card's curve"
        );

        // A square clip that merely coincides with the rounded one takes nothing away: the
        // intersection is still the rounded region.
        let mut inner = DrawList::new(Rect::new(0.0, 0.0, 200.0, 200.0));
        inner.push_clip(Rect::new(0.0, 0.0, 100.0, 100.0), Corners::all(12.0));
        inner.push_clip(Rect::new(0.0, 0.0, 100.0, 100.0), Corners::ZERO);
        inner.push_rect(nid(0), rect_prim(20.0));
        inner.pop_clip();
        inner.pop_clip();
        let clip = inner.plan_batches()[0].clip.expect("a clip is in force");
        assert_eq!(clip.corners.tl, 12.0, "the card's own corner stays round");
    }

    #[test]
    fn a_transform_scales_about_its_origin_and_composes_inside_out() {
        // The origin is the fixed point; composing two scales must equal applying them in
        // turn, or a nested scaled subtree would drift towards the wrong centre.
        let t = Transform::about(crate::foundation::geom::Point::new(20.0, 20.0), 0.5);
        let r = t.apply_rect(Rect::new(10.0, 10.0, 20.0, 20.0));
        assert_eq!(r, Rect::new(15.0, 15.0, 10.0, 10.0));
        assert_eq!(t.apply_corners(Corners::all(8.0)).tl, 4.0);
        assert_eq!(
            t.apply_point(crate::foundation::geom::Point::new(20.0, 20.0)),
            crate::foundation::geom::Point::new(20.0, 20.0)
        );

        let outer = Transform::about(crate::foundation::geom::Point::ZERO, 2.0);
        let composed = outer.then(t);
        let p = crate::foundation::geom::Point::new(3.0, 7.0);
        assert_eq!(composed.apply_point(p), outer.apply_point(t.apply_point(p)));
        // Two scales about different centres are not the identity when their factors cancel:
        // they leave a translation behind, which is why the offset is part of the type.
        assert_eq!(composed.determinant(), 1.0);
        assert_ne!((composed.tx, composed.ty), (0.0, 0.0));

        use crate::layout::Len;
        use crate::render::transform::{TransformList, TransformOperation, TransformOrigin};

        let reference = Rect::new(10.0, 20.0, 100.0, 40.0);
        let origin = TransformOrigin {
            x: Len::Pct(50.0),
            y: Len::Pct(100.0),
        };
        let translate = TransformOperation::Translate {
            x: Len::Pct(-50.0),
            y: Len::Px(10.0),
        };
        let ordered = TransformList::new([
            translate.clone(),
            TransformOperation::Scale { x: 2.0, y: 2.0 },
        ]);
        let reversed =
            TransformList::new([TransformOperation::Scale { x: 2.0, y: 2.0 }, translate]);
        let ordered = ordered.resolve(reference, &origin).unwrap();
        let reversed = reversed.resolve(reference, &origin).unwrap();
        let anchor = crate::foundation::geom::Point::new(60.0, 60.0);
        assert_eq!(
            ordered.apply_point(anchor),
            crate::foundation::geom::Point::new(10.0, 70.0)
        );
        assert_eq!(
            reversed.apply_point(anchor),
            crate::foundation::geom::Point::new(-40.0, 80.0)
        );
        let turn = TransformList::new([TransformOperation::Rotate(std::f32::consts::FRAC_PI_2)]);
        let corner = TransformOrigin {
            x: Len::Px(0.0),
            y: Len::Px(0.0),
        };
        let turned = turn.resolve(reference, &corner).unwrap();
        let right = crate::foundation::geom::Point::new(20.0, 20.0);
        let turned_right = turned.apply_point(right);
        assert!((turned_right.x - 10.0).abs() < 1e-4);
        assert!((turned_right.y - 30.0).abs() < 1e-4);
        let stretch = TransformList::new([TransformOperation::Scale { x: 2.0, y: 0.5 }]);
        let stretched = stretch
            .resolve(
                reference,
                &TransformOrigin {
                    x: Len::Px(0.0),
                    y: Len::Px(0.0),
                },
            )
            .unwrap();
        assert_eq!(
            stretched.apply_point(crate::foundation::geom::Point::new(20.0, 40.0)),
            crate::foundation::geom::Point::new(30.0, 30.0)
        );
        assert_eq!(
            ordered
                .inverse()
                .unwrap()
                .apply_point(ordered.apply_point(p)),
            p
        );
        assert!(
            TransformList::new([TransformOperation::Scale { x: 0.0, y: 0.0 }])
                .resolve(reference, &origin)
                .is_none()
        );

        let start = TransformList::new([TransformOperation::Translate {
            x: Len::Px(20.0),
            y: Len::Px(0.0),
        }]);
        let finish = TransformList::new([
            TransformOperation::Translate {
                x: Len::Pct(50.0),
                y: Len::Px(0.0),
            },
            TransformOperation::Scale { x: 3.0, y: 3.0 },
        ]);
        let middle = start.interpolate(&finish, 0.5).unwrap();
        assert_eq!(
            middle
                .resolve(reference, &origin)
                .unwrap()
                .apply_point(anchor),
            crate::foundation::geom::Point::new(95.0, 60.0)
        );
        let wider = Rect::new(10.0, 20.0, 200.0, 40.0);
        assert_eq!(
            middle
                .resolve(
                    wider,
                    &TransformOrigin {
                        x: Len::Px(0.0),
                        y: Len::Px(0.0)
                    }
                )
                .unwrap()
                .apply_point(wider.origin),
            crate::foundation::geom::Point::new(70.0, 20.0)
        );
        assert_eq!(
            middle.operations().last(),
            Some(&TransformOperation::Scale { x: 2.0, y: 2.0 })
        );
        assert!(
            start
                .interpolate(
                    &TransformList::new([TransformOperation::Scale { x: 2.0, y: 2.0 }]),
                    0.5
                )
                .is_none()
        );
    }

    #[test]
    fn a_rotation_reaches_the_rasteriser_while_an_axis_aligned_scale_is_baked() {
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 200.0, 200.0));
        let rotation = Transform::rotate(std::f32::consts::FRAC_PI_2);
        list.transform = Some(rotation);
        let mut prim = rect_prim(10.0);
        prim.rect = Rect::new(0.0, 0.0, 20.0, 10.0);
        let rotated = list.push_rect(nid(0), prim);

        assert_eq!(
            list.prims.rects[rotated as usize].rect,
            Rect::new(0.0, 0.0, 20.0, 10.0),
            "geometry stays in the primitive's own space"
        );
        assert_eq!(
            list.places.get(PrimKind::Rect, rotated as usize),
            Some(rotation)
        );
        let bounds = list.prim_bounds(PrimRef {
            kind: PrimKind::Rect,
            index: rotated,
        });
        assert!((bounds.origin.x + 10.0).abs() < 1e-4);
        assert!(bounds.origin.y.abs() < 1e-4);
        assert!((bounds.size.w - 10.0).abs() < 1e-4);
        assert!((bounds.size.h - 20.0).abs() < 1e-4);

        list.transform = Some(Transform::translate(5.0, 7.0));
        let translated = list.push_rect(nid(1), prim.clone());
        assert_eq!(list.places.get(PrimKind::Rect, translated as usize), None);
        assert_eq!(
            list.prims.rects[translated as usize].rect,
            Rect::new(5.0, 7.0, 20.0, 10.0)
        );

        list.transform = Some(Transform::scale(2.0, 2.0));
        let uniform = list.push_rect(nid(2), prim.clone());
        assert_eq!(list.places.get(PrimKind::Rect, uniform as usize), None);
        assert_eq!(
            list.prims.rects[uniform as usize].rect,
            Rect::new(0.0, 0.0, 40.0, 20.0)
        );

        list.transform = Some(Transform::scale(2.0, 0.5));
        let stretched = list.push_rect(nid(3), prim);
        assert_eq!(
            list.places.get(PrimKind::Rect, stretched as usize),
            Some(Transform::scale(2.0, 0.5)),
            "a non-uniform scale must keep circles elliptical in the shader"
        );
    }

    #[test]
    fn a_subtree_keeps_the_affine_of_the_primitives_it_copies() {
        let mut tree = crate::tree::Tree::new();
        tree.apply(&crate::tree::Decl::container(
            crate::Id::str("card"),
            crate::tree::NodeKind::Box,
        ));
        let root = tree.find_by_id(crate::Id::str("card")).expect("the card");
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        let rotation = Transform::rotate(0.4);
        list.transform = Some(rotation);
        list.push_rect(root, rect_prim(10.0));

        let (subtree, bounds) = list.subtree(&tree, root);

        assert_eq!(subtree.prims.rects[0].rect, Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(
            subtree.places.get(PrimKind::Rect, 0),
            Some(rotation),
            "a copied primitive must keep the matrix its paint depends on"
        );
        assert!(bounds.size.w > 10.0, "the copied paint still rotates");
    }

    #[test]
    fn a_batch_bounds_cover_the_whole_paint_of_every_primitive() {
        // The renderer skips a batch whose bounds miss the redraw band. Bounds narrower
        // than the paint drop it from every frame that band leaves alone — silently.
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 200.0, 200.0));
        let at = |x: f32, y: f32| RectPrim {
            rect: Rect::new(x, y, 20.0, 20.0),
            ..rect_prim(20.0)
        };
        list.push_rect(nid(0), at(10.0, 10.0));
        list.push_rect(nid(1), at(150.0, 150.0));
        let shadow = ShadowPrim {
            rect: Rect::new(60.0, 60.0, 20.0, 20.0),
            corners: Corners::ZERO,
            colour: Color::WHITE,
            blur: 8.0,
            dx: 0.0,
            dy: 0.0,
            ring: 0.0,
            bound: None,
        };
        list.push_shadow(nid(2), shadow);

        let batches = list.plan_batches();

        assert_eq!(batches.len(), 2, "a kind change splits the run");
        assert_eq!(
            batches[0].bounds,
            Some(Rect::new(10.0, 10.0, 160.0, 160.0)),
            "the union must span both rects"
        );
        assert_eq!(
            batches[1].bounds,
            Some(shadow.painted()),
            "a shadow's falloff paints outside its own rect"
        );
    }

    #[test]
    fn a_backdrop_breaks_the_batch_so_nothing_paints_across_it() {
        // A backdrop rewrites the target in place; a batch spanning it would draw rects
        // that were meant to land after the blur, or blur pixels already drawn over.
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        list.push_rect(nid(0), rect_prim(10.0));
        list.push_backdrop(BackdropEntry {
            owner: nid(2),
            rect: Rect::new(0.0, 0.0, 50.0, 50.0),
            clip: Rect::new(0.0, 0.0, 50.0, 50.0),
            corners: Corners::ZERO,
            radius: 6,
            sigma: 2.0,
            material: BackdropMaterial::PLAIN,
        });
        list.push_rect(nid(1), rect_prim(10.0));

        let batches = list.plan_batches();
        assert_eq!(batches.len(), 2, "the two rects must not share a batch");
        assert!(batches[0].epoch < batches[1].epoch);
    }

    #[test]
    fn a_fill_channel_overrides_only_the_nodes_own_box() {
        // A control's hover layer is a second Box; a background transition must not
        // repaint it, and the overdrawn radii must follow the node's own curve.
        let red = Color::from_rgba8(255, 0, 0, 255);
        let blue = Color::from_rgba8(0, 0, 255, 255);
        let green = Color::from_rgba8(0, 255, 0, 255);
        let decl = crate::tree::Decl::container(crate::Id::str("card"), crate::tree::NodeKind::Box)
            .background(red, Corners::ZERO)
            .shapes(vec![Shape::Box {
                corners: Corners::ZERO,
                fill: green,
                gradient: None,
                border: None,
                shadow: None,
                image: None,
            }]);

        let mut tree = crate::tree::Tree::new();
        tree.apply(&decl);
        // Paint reads the resolved value, which a running leg has moved away from the
        // declaration; writing it here stands in for the resolve step.
        let nid = tree.find_by_id(crate::Id::str("card")).expect("the card");
        let node = tree.get_mut(nid).expect("the card");
        node.paint.current.fill = blue;
        node.paint.current.radius = Corners::all(6.0);
        let list = list_from_tree(&tree, Rect::new(0.0, 0.0, 20.0, 20.0));

        let own = &list.prims.rects[0];
        assert_eq!(own.fill, blue);
        assert_eq!(own.radius.tl, 6.0);
        assert_eq!(
            list.prims.rects[1].fill, green,
            "a decorative box keeps its own fill"
        );
    }

    #[test]
    fn a_border_channel_overrides_only_the_nodes_own_box() {
        // Border width and colour travel on their own clocks. The painted values must
        // reach the stroke of the node's own box without touching decorative boxes.
        let red = Color::from_rgba8(255, 0, 0, 255);
        let green = Color::from_rgba8(0, 255, 0, 255);
        let blue = Color::from_rgba8(0, 0, 255, 255);
        let decl = crate::tree::Decl::container(crate::Id::str("card"), crate::tree::NodeKind::Box)
            .border(red, 2.0)
            .shapes(vec![Shape::Box {
                corners: Corners::ZERO,
                fill: green,
                gradient: None,
                border: Some((green, 2.0)),
                shadow: None,
                image: None,
            }]);

        let mut tree = crate::tree::Tree::new();
        tree.apply(&decl);
        let nid = tree.find_by_id(crate::Id::str("card")).expect("the card");
        let node = tree.get_mut(nid).expect("the card");
        node.paint.current.border_width = Some(4.0);
        node.paint.current.border_color = Some(blue);
        let list = list_from_tree(&tree, Rect::new(0.0, 0.0, 20.0, 20.0));

        assert_eq!(list.prims.rects[0].border, Some((blue, 4.0)));
        assert_eq!(
            list.prims.rects[1].border,
            Some((green, 2.0)),
            "a decorative box keeps its declared stroke"
        );
    }

    #[test]
    fn an_outline_paints_outside_the_border_box() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        let state = crate::render::paint::PaintState::at(crate::render::paint::PaintStyle {
            radius: Corners::all(6.0),
            outline_width: Some(3.0),
            outline_color: Some(red),
            ..crate::render::paint::PaintStyle::BASE
        });
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 100.0, 100.0));

        push_styled_shapes(
            &mut list,
            nid(0),
            &[],
            &state,
            Rect::new(10.0, 20.0, 40.0, 30.0),
            |_, _| None,
            StrokeStyles::SOLID,
        );

        assert_eq!(list.prims.rects.len(), 1);
        let ring = &list.prims.rects[0];
        assert_eq!(ring.rect, Rect::new(7.0, 17.0, 46.0, 36.0));
        assert_eq!(ring.border, Some((red, 3.0)));
        assert_eq!(ring.radius.tl, 9.0);
    }

    #[test]
    fn a_dashed_border_splits_the_own_box_stroke_into_segments() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        let state = crate::render::paint::PaintState::at(crate::render::paint::PaintStyle {
            radius: Corners::all(8.0),
            border_width: Some(2.0),
            border_color: Some(red),
            ..crate::render::paint::PaintStyle::BASE
        });
        let shapes = [Shape::Box {
            corners: Corners::all(8.0),
            fill: Color::TRANSPARENT,
            gradient: None,
            border: Some((red, 2.0)),
            shadow: None,
            image: None,
        }];
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        push_styled_shapes(
            &mut list,
            nid(0),
            &shapes,
            &state,
            Rect::new(10.0, 20.0, 40.0, 30.0),
            |_, _| None,
            StrokeStyles {
                border: StrokeStyle::Dashed,
                outline: StrokeStyle::Solid,
            },
        );

        assert_eq!(list.prims.rects[0].border, None);
        assert!(
            list.prims.rects.len() > 4,
            "the four sides must each carry several dashes"
        );
        assert!(
            !list.prims.lines.is_empty(),
            "rounded corners follow their arc with line primitives"
        );
        assert!(
            list.prims.rects.iter().skip(1).all(|dash| {
                dash.border.is_none() && dash.fill == red && dash.rect.size.w > 0.0
            })
        );
    }

    #[test]
    fn a_dotted_border_places_round_dots_along_the_path() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        let state = crate::render::paint::PaintState::at(crate::render::paint::PaintStyle {
            border_width: Some(2.0),
            border_color: Some(red),
            ..crate::render::paint::PaintStyle::BASE
        });
        let shapes = [Shape::Box {
            corners: Corners::ZERO,
            fill: Color::TRANSPARENT,
            gradient: None,
            border: Some((red, 2.0)),
            shadow: None,
            image: None,
        }];
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        push_styled_shapes(
            &mut list,
            nid(0),
            &shapes,
            &state,
            Rect::new(10.0, 20.0, 40.0, 30.0),
            |_, _| None,
            StrokeStyles {
                border: StrokeStyle::Dotted,
                outline: StrokeStyle::Solid,
            },
        );

        assert_eq!(
            list.prims.rects.len(),
            1,
            "only the unfilled box remains a rect"
        );
        assert_eq!(list.prims.rects[0].border, None);
        assert!(list.prims.lines.len() > 10, "dots run along every side");
        assert!(
            list.prims
                .lines
                .iter()
                .all(|dot| { dot.from == dot.to && dot.thickness == 2.0 && dot.colour == red })
        );
    }

    #[test]
    fn a_dashed_outline_reuses_the_pattern_path() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        let state = crate::render::paint::PaintState::at(crate::render::paint::PaintStyle {
            radius: Corners::all(6.0),
            outline_width: Some(3.0),
            outline_color: Some(red),
            ..crate::render::paint::PaintStyle::BASE
        });
        let mut list = DrawList::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        push_styled_shapes(
            &mut list,
            nid(0),
            &[],
            &state,
            Rect::new(10.0, 20.0, 40.0, 30.0),
            |_, _| None,
            StrokeStyles {
                border: StrokeStyle::Solid,
                outline: StrokeStyle::Dashed,
            },
        );

        assert!(list.prims.rects.len() > 4);
        assert!(
            list.prims
                .rects
                .iter()
                .all(|dash| { dash.border.is_none() && dash.fill == red })
        );
        assert!(
            !list.prims.lines.is_empty(),
            "the ring's rounded corners own the arc dashes"
        );
    }

    #[test]
    fn an_outline_offset_moves_the_ring_outside_or_inside_the_border_edge() {
        let red = Color::from_rgba8(255, 0, 0, 255);
        for (offset, rect, radius) in [
            (4.0, Rect::new(3.0, 13.0, 54.0, 44.0), 12.979_591),
            (-2.0, Rect::new(9.0, 19.0, 42.0, 32.0), 7.0),
        ] {
            let state = crate::render::paint::PaintState::at(crate::render::paint::PaintStyle {
                radius: Corners::all(6.0),
                outline_width: Some(3.0),
                outline_color: Some(red),
                outline_offset: Some(offset),
                ..crate::render::paint::PaintStyle::BASE
            });
            let mut list = DrawList::new(Rect::new(0.0, 0.0, 100.0, 100.0));
            push_styled_shapes(
                &mut list,
                nid(0),
                &[],
                &state,
                Rect::new(10.0, 20.0, 40.0, 30.0),
                |_, _| None,
                StrokeStyles::SOLID,
            );

            assert_eq!(list.prims.rects.len(), 1);
            let ring = &list.prims.rects[0];
            assert_eq!(ring.rect, rect);
            assert_eq!(ring.border, Some((red, 3.0)));
            assert!((ring.radius.tl - radius).abs() < 1e-4);
        }
    }
}
