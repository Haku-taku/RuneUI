//! Pointer routing for the template tree.
//!
//! The router turns raw pointer events into handler events: it pairs a press
//! with the release that ends it. Hit testing alone cannot do this, because a
//! click belongs to the node that was pressed, not to the point it ended on.

use crate::drag::{DragEvent, DragTracker, past_threshold};
use crate::event::{Event, Key, Modifiers, PointerButton};
use crate::geom::{Point, Rect};
use crate::handlers::{self, DragPhase, EventCtx, EventKind};
use crate::hit::{HitBehavior, content_hit_behavior, hit_test_template};
use crate::id::NodeId;
use crate::reconcile::Reconciler;
use crate::sense::Sense;

/// The press a release may complete, if one is still live.
struct Press {
    target: NodeId,
    at: Point,
}

/// Where the pointer and keyboard stand in the template tree between events.
#[derive(Default)]
pub struct Router {
    pressed: Option<Press>,
    /// The node owning the live gesture; moves and the release go here, not to the hover.
    drag: DragTracker<NodeId>,
    /// The node a live drag is over, when it accepts what the drag offers.
    drag_target: Option<NodeId>,
    hovered: Option<NodeId>,
    /// The last surface point the pointer was at; handlers see it during a drag.
    pointer: Option<Point>,
    focused: Option<NodeId>,
    focus_visible: bool,
    modifiers: Modifiers,
    /// The binding that fired since the last frame, with the node that declared it.
    fired_shortcut: Option<(NodeId, crate::shortcut::ShortcutId)>,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    /// The topmost node under the pointer, or `None` when it left the surface.
    pub fn hovered(&self) -> Option<NodeId> {
        self.hovered
    }

    /// The node that owns the live press or drag, if any.
    pub fn captured(&self) -> Option<NodeId> {
        self.drag.state().owner()
    }

    /// Whether the captured press has travelled far enough to be a drag.
    pub fn dragging(&self) -> bool {
        self.drag.is_dragging()
    }

    /// The node a live drag is over that accepts what it offers.
    pub fn drag_target(&self) -> Option<NodeId> {
        self.drag_target
    }

    /// The node that owns the keyboard, if any.
    pub fn focused(&self) -> Option<NodeId> {
        self.focused
    }

    /// Whether focus arrived by keyboard, so a focus ring is expected.
    pub fn focus_visible(&self) -> bool {
        self.focus_visible
    }

    /// The binding that fired since the last frame took it.
    pub fn pending_shortcut(&self) -> Option<(NodeId, crate::shortcut::ShortcutId)> {
        self.fired_shortcut
    }

    /// Take the fired binding, so a build reads it exactly once.
    pub fn take_shortcut(&mut self) -> Option<(NodeId, crate::shortcut::ShortcutId)> {
        self.fired_shortcut.take()
    }

    /// Route one platform event; returns whether any handler ran.
    ///
    /// A click is the pressed node's, cancelled by the drag threshold: a
    /// release more than [`crate::DRAG_THRESHOLD`] from the press was a drag.
    /// Leaving the surface keeps the press, as it keeps a drag's capture; the
    /// button is still down.
    pub fn handle(&mut self, reconciler: &Reconciler, event: &Event) -> bool {
        match event {
            Event::Modifiers(held) => {
                self.modifiers = *held;
                false
            }
            Event::PointerMoved { pos } => {
                self.pointer = Some(*pos);
                self.hovered = hit_test_template(reconciler, *pos);
                // The captured node hears every move, wherever the pointer is; only then
                // does the point decide who a release would land on.
                let Some(transition) = self.drag.moved(*pos) else {
                    return false;
                };
                let ran = self.deliver_drag(reconciler, event, transition);
                self.drag_target = if self.drag.is_dragging() {
                    drop_target_at(reconciler, self.drag.state().owner(), *pos)
                } else {
                    None
                };
                ran
            }
            Event::PointerLeft => {
                self.pointer = None;
                self.hovered = None;
                false
            }
            Event::PointerPressed { pos, button } if *button == PointerButton::Primary => {
                self.pointer = Some(*pos);
                let hit = hit_test_template(reconciler, *pos);
                self.hovered = hit;
                // A press moves focus to the nearest node that subscribes to it; a press
                // on inert ground clears focus instead of parking it on a bare box.
                self.focused = hit.and_then(|target| focusable_ancestor(reconciler, target));
                self.focus_visible = false;
                self.pressed = hit.map(|target| Press { target, at: *pos });
                self.drag_target = None;
                // The gesture is captured by the nearest ancestor that declared it; the
                // click stays the hit node's, as a slider's click is its thumb's.
                if let Some(on) = hit.and_then(|target| drag_source_ancestor(reconciler, target)) {
                    self.drag.press(on, *pos, *button);
                }
                false
            }
            Event::PointerReleased { pos, button } if *button == PointerButton::Primary => {
                let Some(press) = self.pressed.take() else {
                    return false;
                };
                self.pointer = Some(*pos);
                let mut handled = false;
                // The release is the last point of the path: a flick that produced no
                // motion event still crosses the threshold here.
                if !self.drag.is_dragging()
                    && let Some(transition) = self.drag.moved(*pos)
                {
                    handled |= self.deliver_drag(reconciler, event, transition);
                }
                let dragging = self.drag.is_dragging();
                let target = if dragging {
                    drop_target_at(reconciler, self.drag.state().owner(), *pos)
                } else {
                    None
                };
                // Always end the gesture, so a finished press never holds a stale capture.
                if let Some(transition) = self.drag.release(target, *pos) {
                    handled |= self.deliver_drag(reconciler, event, transition);
                }
                self.drag_target = None;
                if dragging || past_threshold(press.at, *pos) {
                    return handled;
                }
                let mut ctx = EventCtx::new(event, press.target, Some(*pos));
                handled | handlers::dispatch(reconciler, EventKind::Click, &mut ctx)
            }
            // Tab walks the focus ring; Shift reverses it.
            Event::KeyPressed { key: Key::Tab } => {
                self.focus_visible = true;
                self.focus_step(reconciler, !self.modifiers.shift);
                false
            }
            // Escape ends a drag in flight; with nothing captured a binding may take it,
            // and otherwise it drops focus.
            Event::KeyPressed { key: Key::Escape } => match self.drag.cancel() {
                Some(transition) => {
                    self.pressed = None;
                    self.drag_target = None;
                    self.deliver_drag(reconciler, event, transition)
                }
                None => match self.resolve_shortcut(reconciler, Key::Escape) {
                    Some((owner, shortcut)) => {
                        self.fire_shortcut(reconciler, event, owner, shortcut);
                        true
                    }
                    None => {
                        self.focused = None;
                        false
                    }
                },
            },
            Event::KeyPressed { key } => match self.resolve_shortcut(reconciler, *key) {
                Some((owner, shortcut)) => self.fire_shortcut(reconciler, event, owner, shortcut),
                None => false,
            },
            _ => false,
        }
    }

    /// The binding a press resolves to, with the node that declared it.
    ///
    /// Every matching binding inside the tree competes: the most specific chord wins, then
    /// the deeper declaration, then the one painted later (a flyout above its panel).
    fn resolve_shortcut(
        &self,
        reconciler: &Reconciler,
        key: Key,
    ) -> Option<(NodeId, crate::shortcut::ShortcutId)> {
        let root = reconciler.root()?;
        let mut best: Option<(u32, u32, u32, NodeId, crate::shortcut::ShortcutId)> = None;
        let mut stack = vec![(root, 0u32)];
        let mut order = 0u32;
        while let Some((id, depth)) = stack.pop() {
            order += 1;
            let Some(node) = reconciler.node(id) else {
                continue;
            };
            if !node.element.interaction.disabled {
                for binding in &node.element.interaction.shortcuts {
                    if !binding.chord.matches(key, self.modifiers) {
                        continue;
                    }
                    let eligible = match binding.scope {
                        crate::shortcut::ShortcutScope::Window => true,
                        crate::shortcut::ShortcutScope::Node => {
                            on_chain(reconciler, id, self.focused)
                                || on_chain(reconciler, id, self.hovered)
                        }
                    };
                    if !eligible {
                        continue;
                    }
                    let candidate = (binding.chord.freedom(), depth, order, id, binding.id);
                    let better = match best {
                        None => true,
                        Some((freedom, best_depth, best_order, _, _)) => {
                            candidate.0 < freedom
                                || (candidate.0 == freedom
                                    && (candidate.1, candidate.2) > (best_depth, best_order))
                        }
                    };
                    if better {
                        best = Some(candidate);
                    }
                }
            }
            // Reversed so the pre-order walk keeps declaration order.
            stack.extend(node.children.iter().rev().map(|child| (*child, depth + 1)));
        }
        best.map(|(_, _, _, owner, shortcut)| (owner, shortcut))
    }

    /// Hand a resolved binding to the node that declared it; bindings do not bubble.
    fn fire_shortcut(
        &mut self,
        reconciler: &Reconciler,
        platform: &Event,
        owner: NodeId,
        shortcut: crate::shortcut::ShortcutId,
    ) -> bool {
        self.fired_shortcut = Some((owner, shortcut));
        let Some(node) = reconciler.node(owner) else {
            return false;
        };
        let mut ctx = EventCtx::new(platform, owner, self.pointer);
        ctx.shortcut = Some(shortcut);
        node.handlers.dispatch(EventKind::Shortcut, &mut ctx) > 0
    }

    /// Hand one gesture transition to the captured node alone.
    ///
    /// Drags do not bubble: the captured node is the one that declared the gesture, and an
    /// ancestor with a handler of its own is a different gesture, not a listener.
    fn deliver_drag(
        &mut self,
        reconciler: &Reconciler,
        platform: &Event,
        transition: DragEvent<NodeId>,
    ) -> bool {
        let owner = match transition {
            DragEvent::Started { on, .. }
            | DragEvent::Moved { on, .. }
            | DragEvent::Dropped { on, .. }
            | DragEvent::Cancelled { on } => on,
        };
        let Some(node) = reconciler.node(owner) else {
            return false;
        };
        // The tracker has no tree, so a local point arrives as the surface point.
        let origin = node.element.state.visual_rect().origin;
        let phase = match transition {
            DragEvent::Started {
                from,
                local,
                button,
                ..
            } => DragPhase::Started {
                from,
                local: local - origin,
                button,
            },
            DragEvent::Moved {
                delta, step, local, ..
            } => DragPhase::Moved {
                delta,
                step,
                local: local - origin,
            },
            DragEvent::Dropped {
                target, at, button, ..
            } => DragPhase::Dropped {
                target: target.and_then(|target| reconciler.node(target).map(|n| n.route)),
                at,
                button,
            },
            DragEvent::Cancelled { .. } => DragPhase::Cancelled,
        };
        let mut ctx = EventCtx::new(platform, owner, self.pointer);
        ctx.drag = Some(phase);
        node.handlers.dispatch(phase.kind(), &mut ctx) > 0
    }

    /// Move focus one step around the ring, wrapping at both ends.
    fn focus_step(&mut self, reconciler: &Reconciler, forward: bool) -> bool {
        let stops = focus_stops(reconciler);
        if stops.is_empty() {
            return false;
        }
        let next = match self
            .focused
            .and_then(|focused| stops.iter().position(|id| *id == focused))
        {
            Some(i) if forward => stops[(i + 1) % stops.len()],
            Some(i) => stops[(i + stops.len() - 1) % stops.len()],
            None if forward => stops[0],
            None => stops[stops.len() - 1],
        };
        if self.focused == Some(next) {
            return false;
        }
        self.focused = Some(next);
        true
    }
}

/// Whether `id` is `start` or one of its ancestors.
fn on_chain(reconciler: &Reconciler, id: NodeId, start: Option<NodeId>) -> bool {
    let mut current = start;
    while let Some(node_id) = current {
        if node_id == id {
            return true;
        }
        current = reconciler.node(node_id).and_then(|node| node.parent);
    }
    false
}

/// The nearest ancestor-or-self that subscribes to focus.
fn focusable_ancestor(reconciler: &Reconciler, start: NodeId) -> Option<NodeId> {
    let mut current = Some(start);
    while let Some(id) = current {
        let node = reconciler.node(id)?;
        if node.element.interaction.sense.contains(Sense::FOCUSABLE) {
            return Some(id);
        }
        current = node.parent;
    }
    None
}

/// The nearest ancestor-or-self that declares the drag gesture.
fn drag_source_ancestor(reconciler: &Reconciler, start: NodeId) -> Option<NodeId> {
    let mut current = Some(start);
    while let Some(id) = current {
        let node = reconciler.node(id)?;
        if node.element.interaction.sense.contains(Sense::DRAG) {
            return Some(id);
        }
        current = node.parent;
    }
    None
}

/// The nearest ancestor-or-self of the node under `pos` that takes the captured drag.
///
/// A drag carrying no payload is a gesture, not a data transfer: any drop target takes it.
fn drop_target_at(
    reconciler: &Reconciler,
    source: Option<NodeId>,
    pos: Point,
) -> Option<NodeId> {
    let payload = source
        .and_then(|source| reconciler.node(source))
        .and_then(|node| node.element.interaction.drag.clone());
    let mut current = hit_test_template(reconciler, pos);
    while let Some(id) = current {
        let node = reconciler.node(id)?;
        let accepts = match &payload {
            Some(data) => node.element.interaction.accepts_drop(data.types()),
            None => node.element.interaction.sense.contains(Sense::DROP),
        };
        if accepts {
            return Some(id);
        }
        current = node.parent;
    }
    None
}

/// Nodes Tab can reach, in document order: they take the pointer and paint something.
fn focus_stops(reconciler: &Reconciler) -> Vec<NodeId> {
    let Some(root) = reconciler.root() else {
        return Vec::new();
    };
    let mut stops = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(node) = reconciler.node(id) else {
            continue;
        };
        if is_focus_stop(node) {
            stops.push(id);
        }
        // Reversed so the pre-order walk keeps declaration order.
        stack.extend(node.children.iter().rev());
    }
    stops
}

fn is_focus_stop(node: &crate::template::Node) -> bool {
    let interaction = &node.element.interaction;
    if !interaction.sense.contains(Sense::FOCUSABLE)
        || interaction.disabled
        || content_hit_behavior(node.element.content.as_deref(), interaction.sense, false)
            == HitBehavior::Ignore
    {
        return false;
    }
    let paints = node.element.paint.shapes.iter().any(shape_paints)
        || node.element.content.is_some();
    let reachable = !node
        .element
        .state
        .visual_rect()
        .intersection(node.element.state.clip.focus)
        .unwrap_or(Rect::ZERO)
        .is_empty();
    paints && reachable
}

fn shape_paints(shape: &crate::draw::Shape) -> bool {
    match shape {
        crate::draw::Shape::Box {
            fill,
            gradient,
            border,
            image,
            ..
        } => fill.a > 0.0 || gradient.is_some() || border.is_some() || image.is_some(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::anim::AnimStore;
    use crate::cx::Cx;
    use crate::dnd::DragData;
    use crate::geom::Size;
    use crate::handlers::DragPhase;
    use crate::layout::{Constraints, LayoutEngine, SizeClass};
    use crate::layout_engine::{BuiltinLayout, MonospaceMeasure};
    use crate::shortcut::{KeyChord, ShortcutId};
    use crate::element::div;
    use crate::template::{ElementId, ElementTree, Template};

    /// Two fixed boxes side by side, each logging its clicks.
    struct Pair {
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Template for Pair {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().row().declare(cx, tree);
            let left = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::geom::Color::from_rgba8(40, 40, 40, 255))
                .sense(Sense::FOCUSABLE)
                .build(cx, tree);
            let right = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::geom::Color::from_rgba8(80, 80, 80, 255))
                .sense(Sense::FOCUSABLE)
                .build(cx, tree);
            tree.child(root, left);
            tree.child(root, right);
            let log = Rc::clone(&self.log);
            tree.on_click(left, move |_| log.borrow_mut().push("left"));
            let log = Rc::clone(&self.log);
            tree.on_click(right, move |_| log.borrow_mut().push("right"));
            root
        }
    }

    type LaidOut = (
        Reconciler,
        NodeId,
        NodeId,
        Rc<RefCell<Vec<&'static str>>>,
    );

    fn laid_out() -> LaidOut {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            Pair {
                log: Rc::clone(&log),
            },
            &mut cx,
        );
        let root = reconciler.root().expect("the pair declares a root");
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let children = reconciler.node(root).expect("root").children.clone();
        (reconciler, children[0], children[1], log)
    }

    fn press(pos: Point) -> Event {
        Event::PointerPressed {
            pos,
            button: PointerButton::Primary,
        }
    }

    fn release(pos: Point) -> Event {
        Event::PointerReleased {
            pos,
            button: PointerButton::Primary,
        }
    }

    /// The click belongs to the pressed node even when the release point moved
    /// onto its neighbour; the threshold, not the release hit, decides.
    #[test]
    fn a_release_within_the_threshold_clicks_the_pressed_node_across_a_boundary() {
        let (reconciler, left, right, log) = laid_out();
        let pressed_at = Point::new(38.0, 20.0);
        let released_at = Point::new(41.0, 20.0);
        assert_eq!(hit_test_template(&reconciler, pressed_at), Some(left));
        assert_eq!(
            hit_test_template(&reconciler, released_at),
            Some(right),
            "the release point is over the other box"
        );

        let mut router = Router::new();
        router.handle(&reconciler, &press(pressed_at));
        assert!(router.handle(&reconciler, &release(released_at)));
        assert_eq!(
            *log.borrow(),
            ["left"],
            "the pressed node is the click target"
        );
    }

    /// A release past the threshold was a drag; it must not also click.
    #[test]
    fn a_release_past_the_drag_threshold_is_not_a_click() {
        let (reconciler, _, _, log) = laid_out();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)));
        assert!(!router.handle(&reconciler, &release(Point::new(30.0, 20.0))));
        assert!(log.borrow().is_empty());
    }

    /// Hover is the topmost hit under the pointer, and leaving the surface clears it.
    #[test]
    fn hover_follows_the_pointer_and_clears_on_leave() {
        let (reconciler, left, right, _) = laid_out();
        let mut router = Router::new();
        router.handle(
            &reconciler,
            &Event::PointerMoved {
                pos: Point::new(10.0, 10.0),
            },
        );
        assert_eq!(router.hovered(), Some(left));
        router.handle(
            &reconciler,
            &Event::PointerMoved {
                pos: Point::new(41.0, 10.0),
            },
        );
        assert_eq!(
            router.hovered(),
            Some(right),
            "moving onto the neighbour moves the hover"
        );
        router.handle(&reconciler, &Event::PointerLeft);
        assert_eq!(router.hovered(), None, "the surface no longer holds hover");
    }

    /// Tab walks the focus stops in document order and wraps; a press focuses what it hit
    /// and shows no ring, while keyboard focus does.
    #[test]
    fn tab_walks_the_focus_ring_and_a_press_focuses_what_it_hit() {
        let (reconciler, left, right, _) = laid_out();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)));
        assert_eq!(router.focused(), Some(left));
        assert!(!router.focus_visible(), "pointer focus shows no ring");

        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab });
        assert_eq!(router.focused(), Some(right), "Tab moves forward");
        assert!(router.focus_visible(), "keyboard focus shows the ring");
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab });
        assert_eq!(router.focused(), Some(left), "the ring wraps at the end");

        router.handle(
            &reconciler,
            &Event::Modifiers(Modifiers {
                shift: true,
                ..Modifiers::NONE
            }),
        );
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab });
        assert_eq!(router.focused(), Some(right), "Shift+Tab walks back");

        router.handle(&reconciler, &press(Point::new(200.0, 200.0)));
        assert_eq!(
            router.focused(),
            None,
            "a press on inert ground clears focus"
        );
    }

    /// A drag source carrying text, a target taking text, and a log of the transitions.
    struct DragScene {
        log: Rc<RefCell<Vec<String>>>,
        accepted: Vec<String>,
    }

    impl Template for DragScene {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().row().declare(cx, tree);
            let source = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::geom::Color::from_rgba8(40, 40, 40, 255))
                .drag_data(DragData::bytes("text/plain", "carried"))
                .build(cx, tree);
            let target = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::geom::Color::from_rgba8(80, 80, 80, 255))
                .accept_drop(self.accepted)
                .build(cx, tree);
            tree.child(root, source);
            tree.child(root, target);

            let log = Rc::clone(&self.log);
            tree.on_drag_started(source, move |_| {
                log.borrow_mut().push(String::from("started"));
            });
            let log = Rc::clone(&self.log);
            tree.on_drag_moved(source, move |ctx| {
                if let Some(DragPhase::Moved { delta, local, .. }) = ctx.drag {
                    log.borrow_mut().push(format!(
                        "moved {:?} local {:?}",
                        (delta.x, delta.y),
                        (local.x, local.y)
                    ));
                }
            });
            let log = Rc::clone(&self.log);
            tree.on_drag_dropped(source, move |ctx| {
                if let Some(DragPhase::Dropped { target, .. }) = ctx.drag {
                    log.borrow_mut().push(format!("dropped {target:?}"));
                }
            });
            let log = Rc::clone(&self.log);
            tree.on_drag_cancelled(source, move |_| {
                log.borrow_mut().push(String::from("cancelled"));
            });
            let log = Rc::clone(&self.log);
            tree.on_click(source, move |_| {
                log.borrow_mut().push(String::from("clicked"));
            });
            root
        }
    }

    fn laid_out_drag(
        accepted: &[&str],
    ) -> (
        Reconciler,
        NodeId,
        NodeId,
        Rc<RefCell<Vec<String>>>,
    ) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            DragScene {
                log: Rc::clone(&log),
                accepted: accepted.iter().map(|s| (*s).to_owned()).collect(),
            },
            &mut cx,
        );
        let root = reconciler.root().expect("the scene declares a root");
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let children = reconciler.node(root).expect("root").children.clone();
        (reconciler, children[0], children[1], log)
    }

    fn moved(pos: Point) -> Event {
        Event::PointerMoved { pos }
    }

    /// The drag owner keeps the pointer past its own box; a release there drops on the
    /// target that takes the payload, and the gesture never also clicks.
    #[test]
    fn a_drag_captures_the_pointer_and_drops_on_a_target_that_takes_the_payload() {
        let (reconciler, source, target, log) = laid_out_drag(&["text/plain"]);
        let target_route = reconciler.node(target).expect("target").route;
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)));
        assert_eq!(router.captured(), Some(source));
        assert!(!router.dragging(), "a press has not travelled yet");

        router.handle(&reconciler, &moved(Point::new(30.0, 20.0)));
        assert!(router.dragging(), "the move crossed the threshold");
        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)));
        assert_eq!(
            router.drag_target(),
            Some(target),
            "the pointer is over a target that takes the payload"
        );
        assert_eq!(
            *log.borrow(),
            ["started", "moved (40.0, 0.0) local (60.0, 20.0)"],
            "the captured source hears the move, in its own space, past its box"
        );

        router.handle(&reconciler, &release(Point::new(60.0, 20.0)));
        assert_eq!(router.captured(), None, "the release ends the capture");
        let dropped = format!("dropped Some({target_route:?})");
        assert_eq!(
            log.borrow().last().map(String::as_str),
            Some(dropped.as_str()),
            "the drop names the target by its declaration path"
        );
        assert!(
            !log.borrow().iter().any(|entry| entry == "clicked"),
            "a travelled release is not a click"
        );
    }

    /// A payload no target accepts lands on nothing, even over a drop target.
    #[test]
    fn a_payload_no_target_accepts_lands_on_nothing() {
        let (reconciler, _, _, log) = laid_out_drag(&["image/png"]);
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)));
        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)));
        assert_eq!(
            router.drag_target(),
            None,
            "the target takes only image/png"
        );
        router.handle(&reconciler, &release(Point::new(60.0, 20.0)));
        assert_eq!(
            log.borrow().last().map(String::as_str),
            Some("dropped None"),
            "the release over an unwilling target lands on nothing"
        );
    }

    /// Escape ends the drag without a drop; the later release neither clicks nor drops.
    #[test]
    fn escape_cancels_a_drag_and_the_release_falls_through() {
        let (reconciler, _, _, log) = laid_out_drag(&["text/plain"]);
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)));
        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)));
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape }));
        assert_eq!(router.captured(), None);
        assert!(!router.handle(&reconciler, &release(Point::new(60.0, 20.0))));
        assert_eq!(
            log.borrow().last().map(String::as_str),
            Some("cancelled"),
            "the cancel is the last thing the source heard"
        );
    }

    const CTRL: Modifiers = Modifiers {
        shift: false,
        ctrl: true,
        alt: false,
        logo: false,
    };

    /// A window binding on the left box and a node binding on the right, both on Ctrl+K.
    struct Scoped {
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Template for Scoped {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().row().declare(cx, tree);
            let chord = KeyChord::new(Key::Char('k'), CTRL);
            let left = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::geom::Color::from_rgba8(40, 40, 40, 255))
                .sense(Sense::FOCUSABLE)
                .window_shortcut(chord, ShortcutId("window"))
                .window_shortcut(
                    KeyChord::new(Key::Escape, Modifiers::NONE),
                    ShortcutId("escape"),
                )
                .window_shortcut(KeyChord::new(Key::Tab, Modifiers::NONE), ShortcutId("tab"))
                .build(cx, tree);
            let right = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::geom::Color::from_rgba8(80, 80, 80, 255))
                .sense(Sense::FOCUSABLE)
                .shortcut(chord, ShortcutId("node"))
                .build(cx, tree);
            tree.child(root, left);
            tree.child(root, right);
            let log = Rc::clone(&self.log);
            tree.on_shortcut(left, move |ctx| {
                if let Some(id) = ctx.shortcut {
                    log.borrow_mut().push(id.0);
                }
            });
            let log = Rc::clone(&self.log);
            tree.on_shortcut(right, move |ctx| {
                if let Some(id) = ctx.shortcut {
                    log.borrow_mut().push(id.0);
                }
            });
            root
        }
    }

    fn laid_out_scoped() -> (
        Reconciler,
        NodeId,
        NodeId,
        Rc<RefCell<Vec<&'static str>>>,
    ) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            Scoped {
                log: Rc::clone(&log),
            },
            &mut cx,
        );
        let root = reconciler.root().expect("the scene declares a root");
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let children = reconciler.node(root).expect("root").children.clone();
        (reconciler, children[0], children[1], log)
    }

    fn ctrl_k() -> Event {
        Event::KeyPressed {
            key: Key::Char('k'),
        }
    }

    /// A window binding answers anywhere; a node binding waits for focus or hover, and
    /// the later-painted node wins a tie.
    #[test]
    fn a_window_binding_answers_anywhere_and_a_node_binding_needs_the_chain() {
        let (reconciler, _, right, log) = laid_out_scoped();
        let mut router = Router::new();
        router.handle(&reconciler, &Event::Modifiers(CTRL));
        router.handle(&reconciler, &ctrl_k());
        assert_eq!(
            *log.borrow(),
            ["window"],
            "no focus, so only the window tier"
        );

        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)));
        assert_eq!(router.hovered(), Some(right));
        router.handle(&reconciler, &ctrl_k());
        assert_eq!(
            *log.borrow(),
            ["window", "node"],
            "hover puts the node binding in reach, and it is painted later"
        );

        router.handle(&reconciler, &Event::PointerLeft);
        router.handle(&reconciler, &press(Point::new(60.0, 20.0)));
        router.handle(&reconciler, &ctrl_k());
        assert_eq!(
            *log.borrow(),
            ["window", "node", "node"],
            "focus alone also puts it in reach"
        );
    }

    /// `Tab` keeps the focus ring even when a binding names it.
    #[test]
    fn tab_stays_the_focus_key() {
        let (reconciler, left, _, log) = laid_out_scoped();
        let mut router = Router::new();
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab });
        assert_eq!(
            router.focused(),
            Some(left),
            "Tab moved focus, not a binding"
        );
        assert!(log.borrow().is_empty(), "the Tab binding never fired");
    }

    /// A binding on `Escape` fires instead of dropping focus; an unbound one drops it.
    #[test]
    fn a_bound_escape_fires_and_an_unbound_one_drops_focus() {
        let (reconciler, _, right, log) = laid_out_scoped();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(60.0, 20.0)));
        assert_eq!(router.focused(), Some(right));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape });
        assert_eq!(*log.borrow(), ["escape"], "the Escape binding fired");
        assert_eq!(router.focused(), Some(right), "a bound Escape keeps focus");

        let (reconciler, left, _, _) = laid_out();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)));
        assert_eq!(router.focused(), Some(left));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape });
        assert_eq!(router.focused(), None, "an unbound Escape drops focus");
    }

    /// A chord that names its modifiers beats one of the same keys that leaves one free,
    /// on the same node and whatever the declaration order.
    #[test]
    fn a_more_specific_chord_wins_the_tie() {
        let log = Rc::new(RefCell::new(Vec::new()));
        struct Chords {
            log: Rc<RefCell<Vec<&'static str>>>,
        }
        impl Template for Chords {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                let root = div()
                    .window_shortcut(
                        KeyChord::new(Key::Char('k'), CTRL).allowing(Modifiers {
                            shift: true,
                            ..Modifiers::NONE
                        }),
                        ShortcutId("free"),
                    )
                    .window_shortcut(KeyChord::new(Key::Char('k'), CTRL), ShortcutId("exact"))
                    .build(cx, tree);
                let log = Rc::clone(&self.log);
                tree.on_shortcut(root, move |ctx| {
                    if let Some(id) = ctx.shortcut {
                        log.borrow_mut().push(id.0);
                    }
                });
                root
            }
        }
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            Chords {
                log: Rc::clone(&log),
            },
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );

        let mut router = Router::new();
        router.handle(&reconciler, &Event::Modifiers(CTRL));
        router.handle(&reconciler, &ctrl_k());
        router.handle(
            &reconciler,
            &Event::Modifiers(Modifiers {
                shift: true,
                ..CTRL
            }),
        );
        router.handle(&reconciler, &ctrl_k());
        assert_eq!(
            *log.borrow(),
            ["exact", "free"],
            "the exact chord wins where both match, and Shift reaches the free one alone"
        );
    }

    /// Depth decides before paint order: a binding buried in the first branch beats a
    /// shallower one painted later in the walk.
    #[test]
    fn the_deeper_declaration_wins_the_same_chord() {
        let log = Rc::new(RefCell::new(Vec::new()));
        struct Nested {
            log: Rc<RefCell<Vec<&'static str>>>,
        }
        impl Template for Nested {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                let chord = KeyChord::new(Key::Char('k'), CTRL);
                let root = div().row().build(cx, tree);
                let first = div().build(cx, tree);
                let deep = div()
                    .window_shortcut(chord, ShortcutId("deep"))
                    .build(cx, tree);
                let shallow = div()
                    .window_shortcut(chord, ShortcutId("shallow"))
                    .build(cx, tree);
                tree.child(root, first);
                tree.child(root, shallow);
                tree.child(first, deep);
                for node in [deep, shallow] {
                    let log = Rc::clone(&self.log);
                    tree.on_shortcut(node, move |ctx| {
                        if let Some(id) = ctx.shortcut {
                            log.borrow_mut().push(id.0);
                        }
                    });
                }
                root
            }
        }
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            Nested {
                log: Rc::clone(&log),
            },
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );

        let mut router = Router::new();
        router.handle(&reconciler, &Event::Modifiers(CTRL));
        router.handle(&reconciler, &ctrl_k());
        assert_eq!(*log.borrow(), ["deep"]);
    }
}
