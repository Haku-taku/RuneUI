//! The template lane's frame: one build of a declared template tree, from `view` to a
//! presented scene.
//!
//! The lane owns the node model, the router and the animation store, and paints through a
//! [`SurfaceHost`] shared with every other lane. It knows nothing about windows or pacing:
//! the process runner and the standalone session hand it a size, a clock and events.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ui_core::layout_engine::BuiltinLayout;
use ui_core::{
    AnimStore, Constraints, CursorShape, Cx, DynTemplate, Event, LayoutEngine, NodeId, Point,
    Reconciler, Rect, Router, SharedSignals, Size, TextBlock, TextMeasure,
};

use crate::clipboard::{ClipboardCommand, ClipboardKind};
use crate::present::{CanvasFrame, PresentStats, PresentTarget, SceneTarget};
use crate::surface::SurfaceHost;
use crate::text_pass::TextPass;

/// Measures through the pass paint draws with, so a wrap is the one the glyphs land in.
struct SurfaceMeasure(Rc<RefCell<TextPass>>);

impl TextMeasure for SurfaceMeasure {
    fn layout(&mut self, block: &TextBlock, max_width: f32) -> Arc<ui_core::InlineLayout> {
        self.0.borrow_mut().layout(block, max_width)
    }

    fn intrinsic(&mut self, block: &TextBlock) -> (Size, Size) {
        self.0.borrow_mut().intrinsic(block)
    }
}

/// The cursor the node under the pointer asks for, through its ancestors.
fn cursor_for(reconciler: &Reconciler, hit: Option<NodeId>) -> CursorShape {
    let mut next = hit;
    while let Some(id) = next {
        let Some(node) = reconciler.node(id) else {
            break;
        };
        if let Some(shape) = node.cursor() {
            return shape;
        }
        next = node.parent;
    }
    CursorShape::Arrow
}

/// The routing facts a frame repaints on.
#[derive(PartialEq)]
struct RouteKey {
    hovered: Option<NodeId>,
    focused: Option<NodeId>,
    focus_visible: bool,
    captured: Option<NodeId>,
    dragging: bool,
    drag_target: Option<NodeId>,
    shortcut: Option<(NodeId, ui_core::ShortcutId)>,
}

/// The template lane for one window: its node model, routing, animation and surface.
pub struct TemplateFrame {
    engine: BuiltinLayout<SurfaceMeasure>,
    reconciler: Reconciler,
    router: Router,
    anim: AnimStore,
    signals: SharedSignals,
    surface: SurfaceHost,
    pointer: Option<Point>,
    cursor: CursorShape,
    /// This frame's canvases, resolved during the build and handed to the presenter.
    canvases: Vec<CanvasFrame>,
    /// A build changed something since the last frame asked to be built.
    dirty: bool,
    /// A router fact moved; only the scopes that read routed state re-declare.
    routing_changed: bool,
    /// Something in the node model is still travelling.
    animating: bool,
    /// Input is held by a modal above this window.
    blocked: bool,
    /// Copies handlers asked for since the host last drained them.
    copies: Vec<ClipboardCommand>,
    /// Pointer steps a build asked for, oldest first.
    nudges: Vec<(f32, f32)>,
    /// A build asked the platform to close this surface.
    close: bool,
    /// The clock the last build read, for the animation store.s own deadlines.
    now: f64,
    /// The style pass this lane runs after reconcile, when the app installed one.
    style_resolver: Option<Rc<crate::style_pass::CssStyleResolver>>,
    /// The root environment the style pass and providers inherit from.
    style_env: Option<Arc<ui_core::Env>>,
}

impl TemplateFrame {
    /// A lane painting through `surface`'s text, over the process's signal store.
    pub fn new(surface: SurfaceHost, signals: SharedSignals) -> Self {
        let engine = BuiltinLayout::new(SurfaceMeasure(Rc::clone(surface.text())));
        Self {
            engine,
            reconciler: Reconciler::new(),
            router: Router::new(),
            anim: AnimStore::new(),
            signals,
            surface,
            pointer: None,
            cursor: CursorShape::Arrow,
            canvases: Vec::new(),
            dirty: true,
            routing_changed: false,
            animating: false,
            blocked: false,
            copies: Vec::new(),
            nudges: Vec::new(),
            close: false,
            now: 0.0,
            style_resolver: None,
            style_env: None,
        }
    }

    /// A lane over a fresh surface measuring through `text`.
    pub fn with_text(text: Rc<RefCell<TextPass>>, signals: SharedSignals) -> Self {
        Self::new(SurfaceHost::with_text(text), signals)
    }

    pub fn surface(&self) -> &SurfaceHost {
        &self.surface
    }

    pub fn surface_mut(&mut self) -> &mut SurfaceHost {
        &mut self.surface
    }

    pub fn signals(&self) -> &SharedSignals {
        &self.signals
    }

    /// Live nodes this frame, held ones included.
    pub fn node_count(&self) -> usize {
        self.reconciler.node_count()
    }

    /// The declaration path of what the pointer was over when it last moved.
    pub fn hit_route(&self) -> Option<ui_core::Id> {
        self.router
            .hovered()
            .and_then(|node| self.reconciler.node(node))
            .map(|node| node.route)
    }

    pub fn frame_number(&self) -> u64 {
        self.surface.frame()
    }

    pub fn set_blocked(&mut self, blocked: bool) {
        self.blocked = blocked;
    }

    /// Install the application API's CSS style pass and root environment.
    pub fn set_style_pass(
        &mut self,
        resolver: Option<Rc<crate::style_pass::CssStyleResolver>>,
        env: Option<Arc<ui_core::Env>>,
    ) {
        self.style_resolver = resolver;
        self.style_env = env;
    }

    pub fn set_pointer(&mut self, pointer: Option<Point>) {
        self.pointer = pointer;
    }

    pub fn cursor(&self) -> CursorShape {
        self.cursor
    }

    /// Whether this surface consumes the pointer: a hovered node or a live gesture.
    pub fn pointer_inside(&self) -> bool {
        self.router.hovered().is_some() || self.router.captured().is_some()
    }

    /// Drop every measured size: faces changed, so every node lays out again.
    pub fn invalidate(&mut self) {
        self.reconciler = Reconciler::new();
        self.dirty = true;
    }

    /// The cursor `at` should show, hit testing the tree as it stands.
    pub fn cursor_shape_at(&self, at: Point) -> CursorShape {
        let hit = ui_core::hit::hit_test_template(&self.reconciler, at);
        cursor_for(&self.reconciler, hit)
    }

    /// Whether a signal was written since the last build.
    pub fn signals_changed(&self) -> bool {
        self.signals.borrow().changed()
    }

    /// Whether a build is owed: an event changed routing or a handler asked for one.
    pub fn is_dirty(&self) -> bool {
        self.dirty || self.routing_changed || self.signals_changed()
    }

    /// Whether the node model is still travelling.
    pub fn is_animating(&self) -> bool {
        self.animating
    }

    /// When this lane's next time-based step is due, if one is.
    pub fn next_wake(&self) -> Option<Duration> {
        if !self.animating {
            return None;
        }
        let now = self.now;
        let next = self
            .anim
            .moving(now)
            .into_iter()
            .filter_map(|motion| {
                let ui_core::anim::Moving::Tween {
                    progress,
                    duration,
                    delay,
                    ..
                } = motion
                else {
                    return None;
                };
                Some(Duration::from_secs_f64(
                    ((1.0 - progress) * duration + delay).max(0.0) as f64,
                ))
            })
            .min();
        // A travelling paint value reports no deadline of its own; the loop must turn again.
        Some(next.unwrap_or(Duration::ZERO))
    }

    /// Take the copies handlers asked for.
    pub fn take_copies(&mut self) -> Vec<ClipboardCommand> {
        std::mem::take(&mut self.copies)
    }

    /// Take the pointer steps a build asked for.
    pub fn take_nudges(&mut self) -> Vec<(f32, f32)> {
        std::mem::take(&mut self.nudges)
    }

    /// Whether a build asked the platform to close this surface; takes the request.
    pub fn take_close(&mut self) -> bool {
        std::mem::take(&mut self.close)
    }

    /// Route one platform event; returns whether anything took it.
    pub fn handle(&mut self, event: &Event) -> bool {
        if self.blocked {
            return false;
        }
        let before = self.route_key();
        let ran = self.router.handle(&self.reconciler, event);
        if let Event::PointerMoved { pos } = event {
            self.pointer = Some(*pos);
        }
        if matches!(event, Event::PointerLeft) {
            self.pointer = None;
        }
        // Hover, focus, capture and drag changes repaint what reads them even when no
        // handler ran, so the state is what decides the frame, not the handler's answer.
        self.routing_changed |= before != self.route_key();
        self.cursor = cursor_for(&self.reconciler, self.router.hovered());
        ran
    }

    /// The routing facts a frame repaints on; compared before and after an event.
    fn route_key(&self) -> RouteKey {
        RouteKey {
            hovered: self.router.hovered(),
            focused: self.router.focused(),
            focus_visible: self.router.focus_visible(),
            captured: self.router.captured(),
            dragging: self.router.dragging(),
            drag_target: self.router.drag_target(),
            shortcut: self.router.pending_shortcut(),
        }
    }

    /// This frame's routed state, translated from the router's nodes to declaration paths.
    fn routing(&mut self) -> ui_core::cx::Routing {
        let mut routing = ui_core::cx::Routing::default();
        if let Some(hit) = self.router.hovered() {
            routing.hovered = self.reconciler.node(hit).map(|node| node.route);
            routing.hovered_scopes = self.reconciler.component_scopes(hit);
        }
        if let Some(focused) = self.router.focused() {
            routing.focused = self.reconciler.node(focused).map(|node| node.route);
            routing.focused_scopes = self.reconciler.component_scopes(focused);
        }
        if let Some(owner) = self.router.captured() {
            routing.drag_owner = self.reconciler.node(owner).map(|node| node.route);
            routing.dragging_scopes = self.reconciler.component_scopes(owner);
            routing.drag_started = self.router.dragging();
        }
        if let Some(target) = self.router.drag_target() {
            routing.drag_target = self.reconciler.node(target).map(|node| node.route);
            routing.drag_target_scopes = self.reconciler.component_scopes(target);
        }
        routing.shortcut = self
            .router
            .take_shortcut()
            .and_then(|(owner, id)| self.reconciler.node(owner).map(|node| (node.route, id)));
        routing.focus_visible = self.router.focus_visible();
        routing
    }

    /// The areas this tree consumes, for a surface that shapes its own input region.
    pub fn consumer_areas(&self) -> Vec<Rect> {
        let mut areas = Vec::new();
        for node in self.reconciler.nodes() {
            if node.held {
                continue;
            }
            if node.hit_behavior() != ui_core::hit::HitBehavior::Opaque {
                continue;
            }
            if let Some(area) = node.visual_rect().intersection(node.clip_mask())
                && !area.is_empty()
            {
                areas.push(area);
            }
        }
        areas
    }

    /// Build this frame: declare, render, lay out, paint, resolve and diff.
    ///
    /// `view` is the app's root for this frame, built against this lane's context.
    pub fn build(
        &mut self,
        (width, height): (u32, u32),
        scale: f32,
        now: f64,
        step: f32,
        pointer: Option<Point>,
        view: impl FnOnce(&mut Cx<'_>) -> Box<dyn DynTemplate>,
    ) -> ui_core::damage::Damage {
        self.pointer = pointer;
        self.now = now;
        self.dirty = false;
        let routing_changed = std::mem::take(&mut self.routing_changed);
        let routing = self.routing();
        let mut cx = Cx::new(
            &mut self.anim,
            self.surface.frame(),
            width,
            height,
            now,
            step,
            scale,
            pointer,
        );
        cx.attach_signals(Rc::clone(&self.signals));
        cx.route(routing);
        if let Some(preference) = crate::style_pass::motion_preference(self.style_env.as_deref()) {
            cx.anim_mut()
                .set_motion(ui_core::anim::MotionPreference::new(
                    matches!(preference, ui_core::view::MotionPreference::Reduced),
                    1.0,
                ));
        }
        cx.attach_style_resolver(
            self.style_resolver
                .clone()
                .map(|resolver| resolver as Rc<dyn ui_core::style::StyleResolver>),
            self.style_env.clone(),
        );
        // 每帧验证快照读取；provider 写入也可能与尺寸或时钟变化同时发生。
        // 信号与快照只重建读取者，未读取 provider 的组件只需样式 pass。
        self.reconciler.queue_routing_dirty(&mut cx);
        let partial = self.reconciler.try_render_dirty(&mut cx);
        // A style-only frame needs a tree to restyle and no scope the local pass
        // declined: a queued reader that cannot re-declare itself is answered by the
        // full build, not by restyling around it.
        let style_only = partial == ui_core::DirtyOutcome::Idle
            && self.reconciler.root().is_some()
            && (routing_changed || self.signals.borrow().style_changed());
        let full = partial != ui_core::DirtyOutcome::Rebuilt && !style_only;
        if full {
            // The declaration reads the root style layer — translations and the initial
            // preferences — so the render runs inside it rather than beside it.
            let reconciler = &mut self.reconciler;
            let run = |cx: &mut Cx<'_>| {
                let root = view(cx);
                reconciler.render(root, cx);
            };
            match self.style_env.clone() {
                Some(env) => {
                    cx.with_env(env, run);
                }
                None => run(&mut cx),
            }
        } else if style_only {
            self.reconciler.restyle(&mut cx);
        }
        // reconciler 将复用、重建和退场作用域的资源合并为完整快照。
        self.surface.declare(&cx);
        self.copies = cx
            .take_copies()
            .into_iter()
            .map(|content| ClipboardCommand::Copy {
                content,
                kind: ClipboardKind::Selection,
            })
            .collect();
        self.nudges = cx.take_pointer_nudges();
        self.close |= cx.take_close_request();
        // Paint values a transition is moving are advanced before layout, so this frame
        // draws them and the next one is asked for while they still travel.
        self.animating = self.reconciler.advance_paint(&mut cx);
        let viewport = Rect::new(0.0, 0.0, width as f32, height as f32);
        if let Some(root) = self.reconciler.root() {
            self.engine.solve(
                &mut self.reconciler,
                root,
                Constraints::loose(Size::new(viewport.size.w, viewport.size.h)),
            );
            let reconciler = &self.reconciler;
            self.surface.paint(|list, images| {
                ui_core::draw::paint_reconciler_with_images(list, reconciler, viewport, images);
            });
        }
        self.canvases = self.surface.resolve(scale);
        let reconciler = &self.reconciler;
        self.surface
            .diff(viewport, |nid| reconciler.node(nid).map(|node| node.route));
        self.cursor = cursor_for(&self.reconciler, self.router.hovered());
        self.surface.damage().clone()
    }

    /// Present the frame [`build`](Self::build) made, then record what the target holds.
    pub fn present(&mut self, target: &mut dyn SceneTarget) -> Result<PresentStats, String> {
        let canvases = std::mem::take(&mut self.canvases);
        self.surface.present(target, &canvases)
    }

    /// Rasterize the frame [`build`](Self::build) made into a presenter with no renderer.
    pub fn present_cpu(
        &mut self,
        renderer: &mut ui_paint::CpuRenderer,
        target: &mut dyn PresentTarget,
        scale: f32,
    ) -> Result<(), String> {
        let canvases = std::mem::take(&mut self.canvases);
        self.surface.present_cpu(renderer, target, &canvases, scale)
    }

    /// A built frame with nothing to show: the build still closes its pictures.
    pub fn skip(&mut self) {
        self.canvases.clear();
        self.surface.skip();
    }
}
