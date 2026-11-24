//! Event handlers attached to template nodes.
//!
//! Handlers are behaviour, not declared data: each declare installs that frame's
//! closures on the spec node, and reconciliation overwrites them without
//! comparing. A closure rebuilt every frame must never mark a node changed, or
//! no rebuilt subtree could ever be skipped.

use std::rc::Rc;

use smallvec::SmallVec;

use crate::event::{Event, PointerButton};
use crate::geom::Point;
use crate::id::{Id, NodeId};

/// The event a handler subscribes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// A primary press released within the drag threshold of where it landed.
    Click,
    /// A press on a `Sense::DRAG` node travelled past the threshold.
    DragStarted,
    /// The captured node's pointer moved.
    DragMoved,
    /// The captured node's press ended; the payload lands where the pointer is.
    DragDropped,
    /// `Escape` ended the drag, which must restore its starting state.
    DragCancelled,
    /// A declared binding on this node matched the press.
    Shortcut,
}

/// The gesture transition a drag handler hears, with the measurements it needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragPhase {
    Started {
        from: Point,
        local: Point,
        button: PointerButton,
    },
    Moved {
        delta: Point,
        step: Point,
        local: Point,
    },
    /// `target` is the declaration path of the node accepting the drop, when one is there.
    Dropped {
        target: Option<Id>,
        at: Point,
        button: PointerButton,
    },
    Cancelled,
}

impl DragPhase {
    /// The handler kind this phase is dispatched as.
    pub fn kind(&self) -> EventKind {
        match self {
            DragPhase::Started { .. } => EventKind::DragStarted,
            DragPhase::Moved { .. } => EventKind::DragMoved,
            DragPhase::Dropped { .. } => EventKind::DragDropped,
            DragPhase::Cancelled => EventKind::DragCancelled,
        }
    }
}

/// One handler closure, shared by every frame that installs it.
pub type Action = Rc<dyn for<'a> Fn(&mut EventCtx<'a>)>;

/// What a handler sees while it runs.
pub struct EventCtx<'a> {
    /// The platform event that produced this dispatch.
    pub event: &'a Event,
    /// The node the pointer or key landed on.
    pub target: NodeId,
    /// The node whose handler is running now; an ancestor while bubbling.
    pub current: NodeId,
    pub pointer: Option<Point>,
    /// The drag transition being delivered; `None` for a click or shortcut.
    pub drag: Option<DragPhase>,
    /// The binding that fired, for a shortcut handler.
    pub shortcut: Option<crate::shortcut::ShortcutId>,
    stopped: bool,
}

impl<'a> EventCtx<'a> {
    pub fn new(event: &'a Event, target: NodeId, pointer: Option<Point>) -> Self {
        Self {
            event,
            target,
            current: target,
            pointer,
            drag: None,
            shortcut: None,
            stopped: false,
        }
    }

    /// Stop the event from bubbling to this node's ancestors.
    ///
    /// Handlers already queued on this node still run, as DOM's `stopPropagation`
    /// allows; the flag is read between nodes.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Whether the running handler sits on the hit node rather than an ancestor.
    pub fn is_target(&self) -> bool {
        self.current == self.target
    }
}

/// The handlers one node holds, in declaration order.
///
/// A node may have several handlers for one event: a control's own behaviour
/// and the action its caller passed in both run.
#[derive(Clone, Default)]
pub struct Handlers {
    entries: SmallVec<[(EventKind, Action); 2]>,
}

impl Handlers {
    pub fn push(&mut self, kind: EventKind, action: Action) {
        self.entries.push((kind, action));
    }

    /// Subscribe to `kind`.
    pub fn on(&mut self, kind: EventKind, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.push(kind, Rc::new(action));
    }

    /// Subscribe a click handler.
    pub fn on_click(&mut self, action: impl Fn(&mut EventCtx<'_>) + 'static) {
        self.on(EventKind::Click, action);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Run every handler for `kind`; returns how many ran.
    pub fn dispatch(&self, kind: EventKind, ctx: &mut EventCtx<'_>) -> usize {
        let mut ran = 0;
        for (entry_kind, action) in &self.entries {
            if *entry_kind != kind {
                continue;
            }
            action(ctx);
            ran += 1;
        }
        ran
    }
}

/// Dispatch `kind` from the hit node up its ancestor chain.
///
/// A child runs before its parent, so a control's own handler sees the event
/// before a card that contains it; the card calls [`EventCtx::stop`] when the
/// press belongs to the child alone. Returns whether any handler ran.
pub fn dispatch(
    reconciler: &crate::reconcile::Reconciler,
    kind: EventKind,
    ctx: &mut EventCtx<'_>,
) -> bool {
    let mut ran = false;
    let mut next = Some(ctx.target);
    while let Some(id) = next {
        if ctx.is_stopped() {
            break;
        }
        let Some(node) = reconciler.node(id) else {
            break;
        };
        ctx.current = id;
        if !node.handlers.is_empty() {
            ran |= node.handlers.dispatch(kind, ctx) > 0;
        }
        next = node.parent;
    }
    ran
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::geom::Color;
    use crate::reconcile::Reconciler;
    use crate::element::{div, text};
    use crate::template::{ElementId, ElementTree, Template};
    use crate::{AnimStore, Cx, PointerButton};

    /// A root, a middle box and a leaf label, so a click has two ancestors.
    struct Chain {
        log: Rc<RefCell<Vec<&'static str>>>,
        middle_stops: bool,
    }

    impl Template for Chain {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().declare(cx, tree);
            let middle = div().build(cx, tree);
            let leaf = text("leaf")
                .color(Color::from_rgba8(255, 255, 255, 255))
                .build(cx, tree);
            tree.child(root, middle);
            tree.child(middle, leaf);

            let log = Rc::clone(&self.log);
            tree.on_click(root, move |_| log.borrow_mut().push("root first"));
            let log = Rc::clone(&self.log);
            tree.on_click(root, move |_| log.borrow_mut().push("root second"));

            if self.middle_stops {
                let log = Rc::clone(&self.log);
                tree.on_click(middle, move |ctx| {
                    log.borrow_mut().push("middle stops");
                    ctx.stop();
                });
            }
            let log = Rc::clone(&self.log);
            tree.on_click(middle, move |_| log.borrow_mut().push("middle"));

            let log = Rc::clone(&self.log);
            tree.on_click(leaf, move |_| log.borrow_mut().push("leaf"));
            root
        }
    }

    fn click_chain(middle_stops: bool) -> Vec<&'static str> {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 200, 100, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            Chain {
                log: Rc::clone(&log),
                middle_stops,
            },
            &mut cx,
        );
        let root = reconciler.root().expect("the chain declares a root");
        let middle = reconciler.node(root).expect("root").children[0];
        let leaf = reconciler.node(middle).expect("middle").children[0];

        let event = crate::event::Event::PointerReleased {
            pos: Point::ZERO,
            button: PointerButton::Primary,
        };
        let mut ctx = EventCtx::new(&event, leaf, None);
        dispatch(&reconciler, EventKind::Click, &mut ctx);
        log.borrow().clone()
    }

    #[test]
    fn a_click_bubbles_from_the_target_through_every_handler() {
        assert_eq!(
            click_chain(false),
            ["leaf", "middle", "root first", "root second"],
            "target first, then ancestors in declaration order",
        );
    }

    #[test]
    fn stop_ends_bubbling_but_keeps_the_rest_of_this_nodes_handlers() {
        assert_eq!(
            click_chain(true),
            ["leaf", "middle stops", "middle"],
            "the stopping handler does not cancel its own node, and the root never runs",
        );
    }
}
