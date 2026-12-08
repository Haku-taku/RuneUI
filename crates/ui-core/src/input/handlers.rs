//! Event handlers attached to template nodes.
//!
//! Handlers are behaviour, not declared data: each declare installs that frame's
//! closures on the spec node, and reconciliation overwrites them without
//! comparing. A closure rebuilt every frame must never mark a node changed, or
//! no rebuilt subtree could ever be skipped.

use std::rc::Rc;

use smallvec::SmallVec;

use crate::foundation::geom::{Point, Size};
use crate::foundation::id::{Id, NodeId};
use crate::input::event::{Event, PointerButton};
use crate::input::sense::Sense;

/// The event a handler subscribes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// A primary press released within the drag threshold of where it landed.
    Click,
    /// Keyboard activation of the focused control, independent of pointer clicks.
    Activate,
    /// Committed text offered to the current menu after editor ownership.
    MenuText,
    /// Committed text bubbling from a focused non-editor control.
    Text,
    /// A secondary press released within the drag threshold of where it landed,
    /// on the nearest node that declared [`Sense::SECONDARY`].
    SecondaryClick,
    /// A middle press released within the drag threshold of where it landed,
    /// on the nearest node that declared [`Sense::MIDDLE`].
    MiddleClick,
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
    /// A foreign drag entered this drop target with the offered types.
    DropEntered,
    /// The foreign drag left this drop target without dropping.
    DropLeft,
    /// A foreign drag delivered its payload to this target.
    Drop,
}

impl EventKind {
    const fn kinds(self) -> EventKinds {
        EventKinds(match self {
            Self::Click => 1 << 0,
            Self::DragStarted => 1 << 1,
            Self::DragMoved => 1 << 2,
            Self::DragDropped => 1 << 3,
            Self::DragCancelled => 1 << 4,
            Self::Shortcut => 1 << 5,
            Self::DropEntered => 1 << 6,
            Self::DropLeft => 1 << 7,
            Self::Drop => 1 << 8,
            Self::SecondaryClick => 1 << 9,
            Self::MiddleClick => 1 << 10,
            Self::Activate => 1 << 11,
            Self::MenuText => 1 << 12,
            Self::Text => 1 << 13,
        })
    }
}

/// A compact subscription set; combine event kinds with `|`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EventKinds(u16);

impl EventKinds {
    /// Whether this subscription includes `kind`.
    pub const fn contains(self, kind: EventKind) -> bool {
        self.0 & kind.kinds().0 != 0
    }

    /// Combine subscriptions without allocating or duplicating event kinds.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) fn sense(self) -> Sense {
        const DRAG: EventKinds = EventKind::DragStarted
            .kinds()
            .union(EventKind::DragMoved.kinds())
            .union(EventKind::DragDropped.kinds())
            .union(EventKind::DragCancelled.kinds());
        let mut sense = Sense::NONE;
        if self.contains(EventKind::Click) {
            sense |= Sense::CLICK;
        }
        if self.contains(EventKind::SecondaryClick) {
            sense |= Sense::SECONDARY;
        }
        if self.contains(EventKind::MiddleClick) {
            sense |= Sense::MIDDLE;
        }
        if self.0 & DRAG.0 != 0 {
            sense |= Sense::DRAG;
        }
        sense
    }
}

impl From<EventKind> for EventKinds {
    fn from(kind: EventKind) -> Self {
        kind.kinds()
    }
}

impl<Other: Into<EventKinds>> std::ops::BitOr<Other> for EventKind {
    type Output = EventKinds;

    fn bitor(self, other: Other) -> Self::Output {
        self.kinds().union(other.into())
    }
}

impl<Other: Into<EventKinds>> std::ops::BitOr<Other> for EventKinds {
    type Output = Self;

    fn bitor(self, other: Other) -> Self::Output {
        self.union(other.into())
    }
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

/// A foreign payload's presence over a drop target.
#[derive(Clone, Debug, PartialEq)]
pub enum DropPhase {
    /// The drag entered this target, offering `types` and permitting `effects`.
    Entered {
        types: Vec<String>,
        effects: crate::input::dnd::DropEffects,
    },
    /// The drag left this target without dropping.
    Left,
    /// The drag released its payload here.
    Dropped(crate::input::dnd::DropReport),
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
    /// Completed click sequence length; zero for events other than Click.
    pub clicks: u32,
    /// Pointer relative to the current handler's untransformed border box.
    pub local: Option<Point>,
    /// The current handler's border-box size before paint transforms.
    pub size: Option<Size>,
    /// The drag transition being delivered; `None` for a click or shortcut.
    pub drag: Option<DragPhase>,
    /// A foreign drag reaching a drop target; `None` for a node's own gesture.
    pub drop: Option<DropPhase>,
    /// The binding that fired, for a shortcut handler.
    pub shortcut: Option<crate::input::shortcut::ShortcutId>,
    pub modifiers: crate::Modifiers,
    /// Injected seconds for committed `Text`/`MenuText`; zero for other kinds.
    pub time: f64,
    activation_claimed: bool,
    stopped: bool,
    command_result: crate::input::shortcut::CommandResult,
    operations: Option<&'a crate::tree::reconcile::Reconciler>,
    task_owner: Option<crate::TaskScope>,
    pub(crate) coalesced: &'a [Point],
}

impl<'a> EventCtx<'a> {
    pub fn new(event: &'a Event, target: NodeId, pointer: Option<Point>) -> Self {
        Self {
            event,
            target,
            current: target,
            pointer,
            clicks: 0,
            local: None,
            size: None,
            drag: None,
            drop: None,
            shortcut: None,
            modifiers: crate::Modifiers::NONE,
            time: 0.0,
            activation_claimed: false,
            stopped: false,
            command_result: crate::input::shortcut::CommandResult::Continue,
            operations: None,
            task_owner: None,
            coalesced: &[],
        }
    }

    /// Intrinsic actions claim once; observation and bubbling remain independent.
    #[doc(hidden)]
    pub fn claim_activation(
        &mut self,
        origin: crate::input::event::ActivationOrigin,
    ) -> Option<crate::input::event::Activation> {
        if std::mem::replace(&mut self.activation_claimed, true) {
            return None;
        }
        Some(crate::input::event::Activation {
            origin,
            modifiers: self.modifiers,
        })
    }

    pub(crate) fn activation_claimed(&self) -> bool {
        self.activation_claimed
    }

    /// Stop the event from bubbling to this node's ancestors.
    ///
    /// Handlers already queued on this node still run, as DOM's `stopPropagation`
    /// allows; the flag is read between nodes.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    /// A declared command accepts by default; opt out before performing any side effects.
    pub fn set_command_result(&mut self, result: crate::input::shortcut::CommandResult) {
        self.command_result = result;
    }

    pub fn command_result(&self) -> crate::input::shortcut::CommandResult {
        self.command_result
    }

    pub(crate) fn locate(&mut self, reconciler: &'a crate::tree::reconcile::Reconciler) {
        self.operations = Some(reconciler);
        self.size = reconciler
            .node(self.current)
            .map(|node| node.visual_rect().size);
        self.local = self.pointer.and_then(|point| {
            crate::render::transform::template_point(reconciler, self.current, point)
        });
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Movement samples in arrival order, including the delivered position.
    /// Positions use surface logical coordinates, like the original event.
    pub fn coalesced_events(&self) -> impl ExactSizeIterator<Item = Event> + '_ {
        let positions = if self.coalesced.is_empty() {
            match self.event {
                Event::PointerMoved { pos } => std::slice::from_ref(pos),
                _ => &[],
            }
        } else {
            self.coalesced
        };
        positions
            .iter()
            .copied()
            .map(|pos| Event::PointerMoved { pos })
    }

    /// Tasks owned by the current handler's mount, not the original target.
    pub fn tasks(&self) -> crate::TaskScope {
        self.task_owner.clone().unwrap_or_else(|| {
            self.operations
                .map_or_else(crate::TaskScope::default, |reconciler| {
                    reconciler.tasks_for(self.current)
                })
        })
    }

    pub fn read_clipboard_text(&self) -> crate::input::clipboard::ClipboardRead {
        match self.operations {
            Some(reconciler) => reconciler.read_clipboard_text(),
            None => crate::input::clipboard::ClipboardRead::unavailable(),
        }
    }

    /// Put text on the clipboard, as a copy action in a handler does.
    pub fn copy_text(&self, text: impl Into<String>) {
        if let Some(reconciler) = self.operations {
            reconciler
                .write_clipboard(crate::input::clipboard::ClipboardContent::Text(text.into()));
        }
    }

    /// Put opaque bytes on the clipboard under one MIME type, such as a PNG image.
    pub fn copy_bytes(&self, mime: impl Into<String>, data: impl Into<std::sync::Arc<Vec<u8>>>) {
        if let Some(reconciler) = self.operations {
            reconciler.write_clipboard(crate::input::clipboard::ClipboardContent::Bytes {
                mime: mime.into(),
                data: data.into(),
            });
        }
    }

    /// Put a path list on the clipboard, copied or cut.
    pub fn copy_files(&self, paths: &[std::path::PathBuf], effect: crate::input::dnd::DropEffect) {
        if let Some(reconciler) = self.operations {
            reconciler.write_clipboard(crate::input::clipboard::ClipboardContent::Files {
                paths: paths.to_vec(),
                effect,
            });
        }
    }

    /// Enqueue a retained scroll operation; the observer does not control submission.
    pub fn scroll_to(
        &self,
        target: &crate::tree::reference::ElementRef,
        options: crate::input::scroll::ScrollToOptions,
    ) -> crate::input::scroll::ScrollRequest {
        match self.operations {
            Some(reconciler) => reconciler.scroll_to(target, options),
            None => crate::input::scroll::ScrollRequest::failed(
                crate::input::scroll::ScrollError::Unavailable,
            ),
        }
    }

    /// Reveal a stable key without requiring its item to be mounted first.
    ///
    /// Acceptance binds both the scroller mount and collection generation. The
    /// observer reports acceptance, not final alignment after smooth motion.
    pub fn scroll_to_key(
        &self,
        target: &crate::ElementRef,
        generation: &crate::CollectionGeneration,
        key: Id,
        alignment: crate::input::scroll::ScrollAlignment,
        behavior: crate::input::scroll::ScrollBehavior,
    ) -> crate::input::scroll::ScrollRequest {
        match self.operations {
            Some(reconciler) => {
                reconciler.scroll_to_key(target, generation.clone(), key, alignment, behavior)
            }
            None => crate::input::scroll::ScrollRequest::failed(
                crate::input::scroll::ScrollError::Unavailable,
            ),
        }
    }

    /// Move an engine-owned scroller named by `Id`, after this turn's routing.
    ///
    /// The counterpart of [`Cx::set_scroll`](crate::cx::Cx::set_scroll) for a control
    /// that knows its target as an author id rather than a bound reference — a
    /// scrollbar driving the scroller it overlays, for example. An axis left `None`
    /// keeps the scroller's current offset; a non-scrollable or removed target is
    /// ignored, like a removed [`ElementRef`](crate::ElementRef).
    pub fn scroll_to_id(&self, target: Id, options: crate::input::scroll::ScrollToOptions) {
        if let Some(reconciler) = self.operations {
            reconciler.scroll_to_id(target, options);
        }
    }

    /// Move keyboard focus to a bound element after this turn's routing settles.
    ///
    /// An unbound target is a no-op. The request captures the current mount and is
    /// applied after declaration and layout; replacement cannot inherit its focus.
    pub fn focus(&self, target: &crate::tree::reference::ElementRef) {
        if let Some(reconciler) = self.operations {
            reconciler.request_focus(target);
        }
    }

    /// Read a bound element's current, untransformed border box during dispatch.
    /// An unattached handler has no layout; invalid bindings retain their error.
    pub fn layout_rect(
        &self,
        target: &crate::ElementRef,
    ) -> Result<Option<crate::Rect>, crate::tree::reference::TargetError> {
        let Some(reconciler) = self.operations else {
            return Ok(None);
        };
        let node = reconciler.resolve(target)?;
        Ok(reconciler.node(node).map(|node| node.visual_rect()))
    }

    /// Convert a surface point into a bound element's local border-box space.
    /// A singular transform or unattached handler has no local point.
    pub fn local_point(
        &self,
        target: &crate::ElementRef,
        point: Point,
    ) -> Result<Option<Point>, crate::tree::reference::TargetError> {
        let Some(reconciler) = self.operations else {
            return Ok(None);
        };
        let node = reconciler.resolve(target)?;
        Ok(crate::render::transform::template_point(
            reconciler, node, point,
        ))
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
    entries: SmallVec<[(EventKinds, Action, Option<crate::TaskScope>); 2]>,
}

impl Handlers {
    pub fn push(&mut self, kinds: impl Into<EventKinds>, action: Action) {
        self.entries.push((kinds.into(), action, None));
    }

    pub(crate) fn bind_owner(&mut self, owner: impl FnOnce() -> crate::TaskScope) {
        if self.entries.iter().any(|(_, _, owner)| owner.is_none()) {
            let scope = owner();
            for (_, _, owner) in &mut self.entries {
                if owner.is_none() {
                    *owner = Some(scope.clone());
                }
            }
        }
    }

    /// Subscribe one closure to a single event kind or a `|` combination.
    pub fn on(
        &mut self,
        kinds: impl Into<EventKinds>,
        action: impl Fn(&mut EventCtx<'_>) + 'static,
    ) {
        self.push(kinds, Rc::new(action));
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
        for (entry_kinds, action, owner) in &self.entries {
            if !entry_kinds.contains(kind) {
                continue;
            }
            let outer = std::mem::replace(&mut ctx.task_owner, owner.clone());
            action(ctx);
            ctx.task_owner = outer;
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
pub fn dispatch<'a>(
    reconciler: &'a crate::tree::reconcile::Reconciler,
    kind: EventKind,
    ctx: &mut EventCtx<'a>,
) -> bool {
    let trace = std::env::var_os("UI_POINTER_TRACE").is_some();
    if trace {
        eprintln!("[dispatch] kind={kind:?} target={:?}", ctx.target);
    }
    if !reconciler.accepts_input(ctx.target) {
        if trace {
            eprintln!("[dispatch] target refused input");
        }
        return false;
    }
    let mut ran = false;
    let mut next = Some(ctx.target);
    while let Some(id) = next {
        if ctx.is_stopped() {
            break;
        }
        let Some(node) = reconciler.node(id) else {
            break;
        };
        if trace {
            let children: Vec<_> = node
                .children
                .iter()
                .filter_map(|child| reconciler.node(*child))
                .map(|child| {
                    (
                        child.id,
                        child.element.state.layout.border_box,
                        child.element.interaction.sense,
                        child.hit_behavior(),
                    )
                })
                .collect();
            eprintln!(
                "[dispatch] node={:?} route={:?} handlers_empty={} sense={:?} disabled={} classes={:?} content={} has_box={} rect={:?} children={:?}",
                id,
                node.route,
                node.handlers.is_empty(),
                node.element.interaction.sense,
                node.is_disabled(),
                node.element.state.runtime_classes,
                node.element.content.is_some(),
                node.element.state.layout.has_box,
                node.element.state.layout.border_box,
                children
            );
        }
        ctx.current = id;
        ctx.locate(reconciler);
        if !node.handlers.is_empty() {
            ran |= node.handlers.dispatch(kind, ctx) > 0;
        }
        next = node.parent;
    }
    ran
}

#[cfg(test)]
mod tests {
    use crate::{Interactive, Styled};
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::foundation::geom::Color;
    use crate::tree::element::{div, text};
    use crate::tree::reconcile::Reconciler;
    use crate::tree::template::{ElementId, ElementTree};
    use crate::view::{TestBuild, test_declaration};
    use crate::{AnimStore, Cx, PointerButton};

    #[test]
    fn combined_subscriptions_store_one_action_and_dispatch_once_in_order() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut tree = ElementTree::new();
        let root = tree.declare_root(div().into_data());
        let first = Rc::clone(&log);
        tree.on(root, EventKind::Click, move |_| first.borrow_mut().push(1));
        let combined = Rc::clone(&log);
        tree.on(
            root,
            EventKind::Click | (EventKind::DragMoved | EventKind::DragDropped) | EventKind::Click,
            move |_| combined.borrow_mut().push(2),
        );
        let last = Rc::clone(&log);
        tree.on(root, EventKind::Click, move |_| last.borrow_mut().push(3));
        assert_eq!(Rc::strong_count(&log), 4, "one capture per registration");
        assert_eq!(tree.handlers_mut(root).entries.len(), 3);
        assert_eq!(
            tree.element_mut(root).unwrap().interaction.sense,
            Sense::CLICK | Sense::DRAG,
        );
        let handlers = tree.handlers_mut(root).clone();
        let event = Event::PointerReleased {
            pos: Point::ZERO,
            button: PointerButton::Primary,
        };
        let mut ctx = EventCtx::new(&event, NodeId::from_raw(0, 0), None);
        for (kind, expected) in [
            (EventKind::Click, vec![1, 2, 3]),
            (EventKind::DragMoved, vec![2]),
            (EventKind::DragDropped, vec![2]),
            (EventKind::DragCancelled, vec![]),
            (EventKind::Shortcut, vec![]),
        ] {
            log.borrow_mut().clear();
            assert_eq!(handlers.dispatch(kind, &mut ctx), expected.len());
            assert_eq!(*log.borrow(), expected);
        }
        let drag_only = tree.declare_root(div().into_data());
        tree.on(
            drag_only,
            EventKind::DragCancelled | EventKind::DragStarted,
            |_| {},
        );
        assert_eq!(
            tree.element_mut(drag_only).unwrap().interaction.sense,
            Sense::DRAG
        );
        let shortcut_only = tree.declare_root(div().into_data());
        tree.on_shortcut(shortcut_only, |_| {});
        assert_eq!(
            tree.element_mut(shortcut_only).unwrap().interaction.sense,
            Sense::NONE
        );
    }

    /// A root, a middle box and a leaf label, so a click has two ancestors.
    struct Chain {
        log: Rc<RefCell<Vec<&'static str>>>,
        middle_stops: bool,
        middle_disabled: bool,
    }

    test_declaration!(Chain);
    impl Chain {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().declare(cx, tree);
            let middle = div().disabled(self.middle_disabled).build(cx, tree);
            let leaf = text("leaf")
                .color(Color::from_rgba8(255, 255, 255, 255))
                .build(cx, tree);
            tree.child(root, middle);
            tree.child(middle, leaf);

            let log = Rc::clone(&self.log);
            tree.on_click(root, move |ctx| {
                assert_eq!(ctx.local, Some(Point::new(90.0, 50.0)));
                assert_eq!(ctx.size, Some(Size::new(200.0, 100.0)));
                log.borrow_mut().push("root first");
            });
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
            tree.on_click(leaf, move |ctx| {
                assert_eq!(ctx.local, Some(Point::new(10.0, 10.0)));
                assert_eq!(ctx.size, Some(Size::new(40.0, 20.0)));
                log.borrow_mut().push("leaf");
            });
            root
        }
    }

    fn click_chain(middle_stops: bool, middle_disabled: bool) -> Vec<&'static str> {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 200, 100, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            Chain {
                log: Rc::clone(&log),
                middle_stops,
                middle_disabled,
            },
            &mut cx,
        );
        let root = reconciler.root().expect("the chain declares a root");
        let middle = reconciler.node(root).expect("root").children[0];
        let leaf = reconciler.node(middle).expect("middle").children[0];
        for (id, rect) in [
            (root, crate::Rect::new(0.0, 0.0, 200.0, 100.0)),
            (middle, crate::Rect::new(10.0, 10.0, 100.0, 60.0)),
            (leaf, crate::Rect::new(20.0, 20.0, 40.0, 20.0)),
        ] {
            reconciler
                .node_mut(id)
                .unwrap()
                .element
                .state
                .layout
                .border_box = rect;
        }
        reconciler
            .node_mut(middle)
            .unwrap()
            .element
            .state
            .paint
            .current
            .transform = crate::render::transform::TransformList::new([
            crate::render::transform::TransformOperation::Translate {
                x: crate::layout::Len::Px(40.0),
                y: crate::layout::Len::Px(0.0),
            },
            crate::render::transform::TransformOperation::Scale { x: 2.0, y: 2.0 },
        ]);
        reconciler
            .node_mut(middle)
            .unwrap()
            .element
            .state
            .paint
            .current
            .transform_origin = crate::render::transform::TransformOrigin {
            x: crate::layout::Len::Px(0.0),
            y: crate::layout::Len::Px(0.0),
        };

        let event = crate::input::event::Event::PointerReleased {
            pos: Point::ZERO,
            button: PointerButton::Primary,
        };
        let mut ctx = EventCtx::new(&event, leaf, Some(Point::new(90.0, 50.0)));
        dispatch(&reconciler, EventKind::Click, &mut ctx);
        log.borrow().clone()
    }

    #[test]
    fn a_click_bubbles_from_the_target_through_every_handler() {
        assert_eq!(
            click_chain(false, false),
            ["leaf", "middle", "root first", "root second"],
            "target first, then ancestors in declaration order",
        );
    }

    #[test]
    fn stop_ends_bubbling_but_keeps_the_rest_of_this_nodes_handlers() {
        assert_eq!(
            click_chain(true, false),
            ["leaf", "middle stops", "middle"],
            "the stopping handler does not cancel its own node, and the root never runs",
        );
    }

    #[test]
    fn a_disabled_ancestor_stops_activation_before_any_handler() {
        assert_eq!(
            click_chain(false, true),
            Vec::<&'static str>::new(),
            "a disabled container is inert for its whole subtree"
        );
    }
}
