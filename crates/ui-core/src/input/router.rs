//! Pointer routing for the template tree.
//!
//! The router turns raw pointer events into handler events: it pairs a press
//! with the release that ends it. Hit testing alone cannot do this, because a
//! click belongs to the node that was pressed, not to the point it ended on.

use crate::foundation::collections::FastSet;
use crate::foundation::geom::Point;
use crate::foundation::id::NodeId;
use crate::input::drag::{DragEvent, DragTracker, past_threshold};
use crate::input::edit::EditorCommand;
use crate::input::event::{Event, Key, Modifiers, PointerButton};
use crate::input::handlers::{self, DragPhase, EventCtx, EventKind};
use crate::input::hit::hit_test_template;
use crate::input::indication::{InteractionEvent as Interaction, PressId};
use crate::input::sense::Sense;
use crate::input::shortcut::{CommandResult, KeyChord, ShortcutId, ShortcutScope};
use crate::tree::reconcile::Reconciler;

mod embedded;
mod focus;

/// The press a release may complete, if one is still live.
#[derive(Clone, Copy)]
struct Press {
    target: NodeId,
}

#[derive(Clone, Copy)]
struct Click {
    target: NodeId,
    at: Point,
    time: f64,
    count: u32,
}

#[derive(Clone, Copy)]
struct ClickPress {
    click: Click,
    moved: bool,
}

#[derive(Clone, Copy)]
struct KeyboardPress {
    target: NodeId,
    focus: Option<NodeId>,
    keys: crate::input::event::ActivationKeys,
}

/// A drag owned by another application, and the target it is over.
struct ForeignDrag {
    types: Vec<String>,
    effects: crate::input::dnd::DropEffects,
    target: Option<NodeId>,
}

#[derive(Clone, Copy)]
enum ShortcutCandidate {
    Binding(NodeId, ShortcutId, ShortcutScope),
    Edit(NodeId, EditorCommand),
    Ambiguous,
    DismissPopup,
    ExitExplicitScope,
    Menu(NodeId, crate::view::MenuNavigation, Key),
}

/// Where the pointer and keyboard stand in the template tree between events.
#[derive(Default)]
pub struct Router {
    embedded_capture: Option<embedded::Capture>,
    embedded_hover: Option<embedded::Owner>,
    embedded_focus: Option<embedded::Owner>,
    embedded_suspended: bool,
    native_focused: Option<bool>,
    embedded_shortcuts: Vec<Key>,
    indication_press: Option<(NodeId, PressId)>,
    press_sequence: PressId,
    input_time: f64,
    timing: crate::input::PointerTiming,
    completed: [Option<Click>; 3],
    click_presses: [Option<ClickPress>; 3],
    pressed: Option<Press>,
    keyboard_press: Option<KeyboardPress>,
    /// The live secondary press's target, when the press landed on a node that
    /// declared [`Sense::SECONDARY`]. The release decides whether it was a click.
    secondary_press: Option<Press>,
    /// The live middle press's target, when the press landed on a node that
    /// declared [`Sense::MIDDLE`].
    middle_press: Option<Press>,
    /// The node owning the live gesture; moves and the release go here, not to the hover.
    drag: DragTracker<NodeId>,
    selecting: Option<NodeId>,
    /// The node a live drag is over, when it accepts what the drag offers.
    drag_target: Option<NodeId>,
    hovered: Option<NodeId>,
    /// The last surface point the pointer was at; handlers see it during a drag.
    pointer: Option<Point>,
    focused: Option<NodeId>,
    focus_scopes: focus::FocusScopes,
    focus_visible: bool,
    pending_collection_focus: Option<focus::CollectionFocus>,
    /// The last focused key of a composite collection, so Tab re-enters there.
    last_composite_focus: Option<(crate::CollectionGeneration, crate::Id)>,
    menu_focus_exit: Option<(NodeId, bool)>,
    modifiers: Modifiers,
    /// The binding that fired since the last frame, with the node that declared it.
    fired_shortcut: Option<(NodeId, crate::input::shortcut::ShortcutId)>,
    command_result: CommandResult,
    editor_command: Option<(NodeId, EditorCommand)>,
    /// A payload from another application, while it is over this surface.
    foreign: Option<ForeignDrag>,
    /// A drag this app asked the host to run as an operating-system drag.
    native: Option<(
        crate::input::dnd::DragData,
        Option<crate::foundation::geom::Rect>,
        Point,
    )>,
    /// The node whose `drag_out` gesture the host is running.
    native_source: Option<NodeId>,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_pointer_timing(&mut self, timing: crate::input::PointerTiming) {
        self.timing = timing;
        self.reset_clicks();
    }

    pub fn press_clicks(&self) -> u32 {
        self.click_presses[0].map_or(0, |press| press.click.count)
    }

    pub fn reset_clicks(&mut self) {
        self.completed = [None; 3];
        self.click_presses = [None; 3];
    }

    fn track_click(&mut self, reconciler: &Reconciler, event: &Event, now: f64) -> u32 {
        for completed in &mut self.completed {
            if completed.is_some_and(|click| !live_target(reconciler, click.target)) {
                *completed = None;
            }
        }
        match event {
            Event::PointerPressed { pos, button } => {
                let index = button_index(*button);
                let previous = self.completed[index].take();
                self.click_presses[index] = hit_test_template(reconciler, *pos).map(|target| {
                    let count = previous
                        .filter(|click| {
                            click.target == target
                                && now >= click.time
                                && now - click.time <= self.timing.multi_click.as_secs_f64()
                                && (pos.x - click.at.x).abs() <= self.timing.multi_click_slop
                                && (pos.y - click.at.y).abs() <= self.timing.multi_click_slop
                        })
                        .map_or(1, |click| click.count.saturating_add(1));
                    ClickPress {
                        click: Click {
                            target,
                            at: *pos,
                            time: now,
                            count,
                        },
                        moved: false,
                    }
                });
            }
            Event::PointerMoved { pos } => {
                for press in self.click_presses.iter_mut().flatten() {
                    press.moved |= past_threshold(press.click.at, *pos);
                }
            }
            Event::PointerReleased { pos, button } => {
                let index = button_index(*button);
                if let Some(press) = self.click_presses[index].take()
                    && !press.moved
                    && !past_threshold(press.click.at, *pos)
                    && now.is_finite()
                    && now >= press.click.time
                    && live_target(reconciler, press.click.target)
                {
                    self.completed[index] = Some(Click {
                        at: *pos,
                        time: now,
                        ..press.click
                    });
                    return press.click.count;
                }
                self.completed[index] = None;
            }
            Event::Focused(false) | Event::PointerCancelled | Event::KeyPressed { .. } => {
                self.reset_clicks()
            }
            _ => {}
        }
        0
    }

    /// The topmost node under the pointer, or `None` when it left the surface.
    pub fn hovered(&self) -> Option<NodeId> {
        self.hovered
    }

    /// The node that owns the live press or drag, if any.
    pub fn captured(&self) -> Option<NodeId> {
        if let Some(capture) = &self.embedded_capture {
            return Some(capture.owner.node);
        }
        self.selecting.or_else(|| self.drag.state().owner())
    }

    #[doc(hidden)]
    pub fn selecting(&self) -> Option<NodeId> {
        self.selecting
    }

    #[doc(hidden)]
    pub fn cancel_selection(&mut self, reconciler: &Reconciler, now: f64) {
        if self.selecting.take().is_some() {
            self.cancel_press(reconciler, now);
        }
    }

    /// The node a live primary press landed on, before it becomes a drag or a click.
    pub fn pressed(&self) -> Option<NodeId> {
        self.pressed
            .as_ref()
            .map(|press| press.target)
            .or_else(|| self.keyboard_press.map(|press| press.target))
    }

    #[doc(hidden)]
    pub fn cancel_press(&mut self, reconciler: &Reconciler, now: f64) {
        self.end_indication(reconciler, now, false);
        self.keyboard_press = None;
        self.pressed = None;
        self.reset_clicks();
    }

    fn end_indication(&mut self, reconciler: &Reconciler, now: f64, released: bool) {
        if let Some((owner, press)) = self.indication_press.take()
            && let Some(node) = reconciler.node(owner)
        {
            let interaction = if released {
                Interaction::PressReleased { press }
            } else {
                Interaction::PressCancelled { press }
            };
            node.element.state.indication.interact(interaction, now);
        }
    }

    fn start_indication(
        &mut self,
        reconciler: &Reconciler,
        hit: NodeId,
        position: Point,
        now: f64,
    ) {
        let mut current = Some(hit);
        while let Some(owner) = current {
            let Some(node) = reconciler.node(owner) else {
                break;
            };
            if node.element.interaction.indication.is_some() {
                if let Some(origin) =
                    crate::render::transform::template_point(reconciler, owner, position)
                {
                    let press = self.press_sequence.next();
                    self.indication_press = Some((owner, press));
                    node.element
                        .state
                        .indication
                        .interact(Interaction::PressStarted { press, origin }, now);
                }
                break;
            }
            current = node.parent;
        }
    }

    /// Recheck capture after a committed declaration changes input eligibility.
    #[doc(hidden)]
    pub fn settle_interactions(&mut self, reconciler: &Reconciler, now: f64) {
        self.input_time = now;
        self.prune_input(reconciler);
        self.settle_embedded(reconciler);
    }

    /// Whether the captured press has travelled far enough to be a drag.
    pub fn dragging(&self) -> bool {
        self.drag.is_dragging()
    }

    /// An active local geometry gesture, excluding payload transfer and selection.
    #[doc(hidden)]
    pub fn captured_gesture(&self, reconciler: &Reconciler) -> Option<NodeId> {
        if !self.drag.is_dragging() {
            return None;
        }
        self.drag.state().owner().filter(|owner| {
            reconciler.accepts_input(*owner)
                && reconciler
                    .node(*owner)
                    .is_some_and(|node| node.element.interaction.drag.is_none())
        })
    }

    /// The node a live drag is over that accepts what it offers.
    ///
    /// Includes a foreign drag, so a target can highlight an external payload through
    /// the same routed fact as an in-app one.
    pub fn drag_target(&self) -> Option<NodeId> {
        self.drag_target
            .or_else(|| self.foreign.as_ref().and_then(|drag| drag.target))
    }

    /// Take the operating-system drag a `drag_out` gesture asked for.
    pub fn take_native_drag(
        &mut self,
    ) -> Option<(
        crate::input::dnd::DragData,
        Option<crate::foundation::geom::Rect>,
        Point,
    )> {
        self.native.take()
    }

    #[doc(hidden)]
    pub fn native_drag_source(&self) -> Option<NodeId> {
        self.native_source
    }

    /// The node that owns the keyboard, if any.
    pub fn focused(&self) -> Option<NodeId> {
        self.focused
    }

    /// Whether focus arrived by keyboard, so a focus ring is expected.
    pub fn focus_visible(&self) -> bool {
        self.focus_visible
    }

    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// Move keyboard focus to a live eligible element within active constraints.
    ///
    /// A control steering focus by itself does so for the keyboard, so the ring shows.
    /// Returns whether focus moved.
    pub fn focus(&mut self, reconciler: &Reconciler, node: NodeId) -> bool {
        self.settle_focus(reconciler, [node])
    }

    /// Drop focus whose node left the live tree, as a removed element does.
    pub fn forget_removed(&mut self, reconciler: &Reconciler) -> bool {
        self.settle_focus(reconciler, [])
    }

    fn prune_clicks(&mut self, reconciler: &Reconciler) {
        if self
            .completed
            .iter()
            .flatten()
            .any(|click| !live_target(reconciler, click.target))
            || self
                .click_presses
                .iter()
                .flatten()
                .any(|press| !live_target(reconciler, press.click.target))
        {
            self.reset_clicks();
        }
    }

    fn prune_input(&mut self, reconciler: &Reconciler) {
        if self.keyboard_press.is_some_and(|press| {
            press.focus != self.focused
                || !live_target(reconciler, press.target)
                || reconciler
                    .node(press.target)
                    .is_none_or(|node| node.element.interaction.activation_keys != Some(press.keys))
        }) {
            self.keyboard_press = None;
        }
        if self
            .indication_press
            .is_some_and(|(owner, _)| !live_target(reconciler, owner))
        {
            self.end_indication(reconciler, self.input_time, false);
        }
        if self
            .pressed
            .is_some_and(|press| !live_target(reconciler, press.target))
        {
            self.cancel_press(reconciler, self.input_time);
        }
        if self
            .secondary_press
            .is_some_and(|press| !live_target(reconciler, press.target))
        {
            self.secondary_press = None;
        }
        if self
            .middle_press
            .is_some_and(|press| !live_target(reconciler, press.target))
        {
            self.middle_press = None;
        }
        if self
            .selecting
            .is_some_and(|target| !live_target(reconciler, target))
        {
            self.cancel_selection(reconciler, self.input_time);
        }
        if self
            .drag
            .state()
            .owner()
            .is_some_and(|target| !live_target(reconciler, target))
            && let Some(transition) = self.drag.cancel()
        {
            self.drag_target = None;
            self.deliver_drag(reconciler, &Event::PointerCancelled, transition);
        }
        self.hovered = self
            .pointer
            .and_then(|point| hit_test_template(reconciler, point));
        self.fired_shortcut = self
            .fired_shortcut
            .filter(|(owner, _)| live_target(reconciler, *owner));
        self.drag_target = self
            .drag_target
            .filter(|target| live_target(reconciler, *target));
        if let Some(session) = &mut self.foreign {
            session.target = session
                .target
                .filter(|target| live_target(reconciler, *target));
        }
    }

    /// The binding that fired since the last frame took it.
    pub fn pending_shortcut(&self) -> Option<(NodeId, crate::input::shortcut::ShortcutId)> {
        self.fired_shortcut
    }

    /// The last event's command ownership, separate from frame demand and notifications.
    pub fn editor_command(&self) -> Option<(NodeId, EditorCommand)> {
        self.editor_command
    }

    pub fn command_result(&self) -> CommandResult {
        self.command_result
    }

    /// Take the fired binding, so a build reads it exactly once.
    pub fn take_shortcut(&mut self) -> Option<(NodeId, crate::input::shortcut::ShortcutId)> {
        self.fired_shortcut.take()
    }

    /// Invoke one live semantic target without manufacturing a pointer gesture.
    pub fn activate(
        &mut self,
        reconciler: &Reconciler,
        target: &crate::ElementRef,
    ) -> Result<CommandResult, crate::tree::reference::TargetError> {
        let target = reconciler.resolve(target)?;
        if !live_target(reconciler, target) {
            return Ok(CommandResult::Disabled);
        }
        let Some(node) = reconciler.node(target) else {
            return Err(crate::tree::reference::TargetError::Removed);
        };
        if node.semantics().read_only == Some(true) {
            return Ok(CommandResult::Disabled);
        }
        self.keyboard_press = None;
        let event = Event::Activate;
        let mut context = EventCtx::new(&event, target, None);
        context.modifiers = self.modifiers;
        context.locate(reconciler);
        Ok(
            if node.handlers.dispatch(EventKind::Activate, &mut context) > 0 {
                CommandResult::Handled
            } else {
                CommandResult::Continue
            },
        )
    }

    /// Route one platform event; returns whether any handler ran.
    ///
    /// A click is the pressed node's, cancelled by the drag threshold: a
    /// release more than [`crate::DRAG_THRESHOLD`] from the press was a drag.
    /// Leaving the surface keeps the press, as it keeps a drag's capture; the
    /// button is still down.
    pub fn handle(&mut self, reconciler: &Reconciler, event: &Event, now: f64) -> bool {
        self.handle_with_samples(reconciler, event, now, &[])
    }

    #[doc(hidden)]
    pub fn pointer_move_boundary(&self, reconciler: &Reconciler, position: Point) -> bool {
        if self.captured_gesture(reconciler).is_some() {
            return drop_target_at(reconciler, self.drag.state().owner(), position)
                != self.drag_target;
        }
        hit_test_template(reconciler, position) != self.hovered
            || (self.drag.is_dragging()
                && drop_target_at(reconciler, self.drag.state().owner(), position)
                    != self.drag_target)
            || self
                .click_presses
                .iter()
                .flatten()
                .any(|press| !press.moved && past_threshold(press.click.at, position))
            || matches!(self.drag.state(), crate::DragState::Pressed { at, .. }
                if past_threshold(at, position))
    }

    #[doc(hidden)]
    pub fn handle_with_samples(
        &mut self,
        reconciler: &Reconciler,
        event: &Event,
        now: f64,
        samples: &[Point],
    ) -> bool {
        self.input_time = now;
        self.command_result = CommandResult::Continue;
        self.editor_command = None;
        self.refresh_focus_policy(reconciler);
        self.prune_input(reconciler);
        self.settle_embedded(reconciler);
        if let Some(handled) = self.route_embedded(reconciler, event, now) {
            self.sync_embedded_focus(reconciler);
            return handled;
        }
        let handled = self.handle_ordinary(reconciler, event, now, samples);
        self.sync_embedded_focus(reconciler);
        handled
    }

    fn handle_ordinary(
        &mut self,
        reconciler: &Reconciler,
        event: &Event,
        now: f64,
        samples: &[Point],
    ) -> bool {
        self.command_result = CommandResult::Continue;
        self.editor_command = None;
        self.input_time = now;
        self.refresh_focus_policy(reconciler);
        self.prune_input(reconciler);
        if matches!(
            event,
            Event::PointerPressed {
                button: PointerButton::Primary,
                ..
            }
        ) && self.pressed.is_some()
        {
            self.cancel_press(reconciler, now);
        }
        let clicks = self.track_click(reconciler, event, now);
        match event {
            Event::Focused(false) | Event::PointerCancelled => {
                if matches!(event, Event::Focused(false)) {
                    self.modifiers = Modifiers::NONE;
                    self.menu_focus_exit = None;
                }
                self.keyboard_press = None;
                self.cancel_selection(reconciler, now);
                self.cancel_press(reconciler, now);
                self.secondary_press = None;
                self.middle_press = None;
                self.drag_target = None;
                match self.drag.cancel() {
                    Some(transition) => self.deliver_drag(reconciler, event, transition),
                    None => false,
                }
            }
            Event::Modifiers(held) => {
                self.modifiers = *held;
                if !held.is_empty() {
                    self.keyboard_press = None;
                }
                false
            }
            Event::Text(text) => {
                if text != " " {
                    self.keyboard_press = None;
                }
                if self
                    .focused
                    .and_then(|target| reconciler.editor(target))
                    .is_some()
                    || self.modifiers.ctrl
                    || self.modifiers.alt
                    || self.modifiers.logo
                {
                    return false;
                }
                if let Some(focused) = self.focused {
                    let mut context = EventCtx::new(event, focused, self.pointer);
                    context.modifiers = self.modifiers;
                    context.time = now;
                    context.locate(reconciler);
                    if handlers::dispatch(reconciler, EventKind::Text, &mut context) {
                        self.focus_visible = true;
                        return true;
                    }
                }
                let Some((root, _)) = reconciler.input_menu() else {
                    return false;
                };
                let mut context = EventCtx::new(event, root, self.pointer);
                context.modifiers = self.modifiers;
                context.time = now;
                context.locate(reconciler);
                let handled = handlers::dispatch(reconciler, EventKind::MenuText, &mut context);
                if handled {
                    self.focus_visible = true;
                }
                handled
            }

            Event::Dnd(dnd) => self.foreign_dnd(reconciler, dnd),
            Event::PointerMoved { pos } => {
                self.pointer = Some(*pos);
                self.hovered = hit_test_template(reconciler, *pos);
                // The captured node hears every move, wherever the pointer is; only then
                // does the point decide who a release would land on.
                let Some(transition) = self.drag.moved(*pos) else {
                    return false;
                };
                let ran = self.deliver_drag_with_samples(reconciler, event, transition, samples);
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
                self.keyboard_press = None;
                self.selecting = None;
                self.pointer = Some(*pos);
                let hit = hit_test_template(reconciler, *pos);
                if std::env::var_os("UI_POINTER_TRACE").is_some() {
                    eprintln!(
                        "[pointer] press at {:?} hit={:?} route={:?}",
                        pos,
                        hit,
                        hit.and_then(|id| reconciler.node(id))
                            .map(|node| (node.id, node.route))
                    );
                }
                self.hovered = hit;
                // An outside press dismisses the topmost popup and is consumed: it must
                // not also activate whatever the panel covered.
                if reconciler.dismiss_top_popup_on_outside_press(hit) {
                    self.pressed = None;
                    self.drag_target = None;
                    return true;
                }
                // A press moves focus to the nearest node that subscribes to it; a press
                // on inert ground clears focus instead of parking it on a bare box.
                let preserve_editor = hit.is_some_and(|target| {
                    pointer_focus_policy(reconciler, target)
                        == crate::input::PointerFocus::PreserveEditor
                }) && self
                    .focused
                    .and_then(|node| reconciler.editor(node))
                    .is_some();
                let target = if preserve_editor {
                    self.focused
                } else {
                    hit.and_then(|target| focus::focusable_ancestor(reconciler, target))
                };
                if preserve_editor {
                    self.focus_visible = false;
                } else if !hit.is_some_and(|hit| reconciler.popup_retains_pointer_focus(hit)) {
                    self.request_focus(reconciler, target, false);
                }
                self.pressed = hit.map(|target| Press { target });
                if let Some(hit) = hit {
                    self.start_indication(reconciler, hit, *pos, now);
                }
                self.drag_target = None;
                // The gesture is captured by the nearest ancestor that declared it; the
                // click stays the hit node's, as a slider's click is its thumb's.
                if let Some(owner) = hit.and_then(|target| pointer_owner(reconciler, target)) {
                    match owner {
                        PointerOwner::Selection(on) => self.selecting = Some(on),
                        PointerOwner::Drag(on) => self.drag.press(on, *pos, *button),
                    }
                }
                false
            }
            Event::PointerReleased { pos, button } if *button == PointerButton::Primary => {
                self.end_indication(reconciler, now, true);
                self.selecting = None;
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
                if dragging || clicks == 0 {
                    return handled;
                }
                if std::env::var_os("UI_POINTER_TRACE").is_some() {
                    eprintln!(
                        "[pointer] release at {:?} target={:?} route={:?} clicks={clicks}",
                        pos,
                        press.target,
                        reconciler
                            .node(press.target)
                            .map(|node| (node.id, node.route))
                    );
                }
                let mut ctx = EventCtx::new(event, press.target, Some(*pos));
                ctx.modifiers = self.modifiers;
                ctx.clicks = clicks;
                handled | handlers::dispatch(reconciler, EventKind::Click, &mut ctx)
            }
            Event::PointerPressed { pos, button } if *button == PointerButton::Secondary => {
                self.pointer = Some(*pos);
                let hit = hit_test_template(reconciler, *pos);
                self.hovered = hit;
                // The secondary button does not move keyboard focus: it opens a menu
                // or starts a payload gesture, not navigation.
                let target = hit.and_then(|id| sense_ancestor(reconciler, id, Sense::SECONDARY));
                self.secondary_press = target.map(|target| Press { target });
                target.is_some()
            }
            Event::PointerReleased { pos, button } if *button == PointerButton::Secondary => {
                let Some(press) = self.secondary_press.take() else {
                    return false;
                };
                self.pointer = Some(*pos);
                if clicks == 0 || !live_target(reconciler, press.target) {
                    return false;
                }
                let mut ctx = EventCtx::new(event, press.target, Some(*pos));
                ctx.modifiers = self.modifiers;
                ctx.clicks = clicks;
                handlers::dispatch(reconciler, EventKind::SecondaryClick, &mut ctx)
            }
            Event::PointerPressed { pos, button } if *button == PointerButton::Middle => {
                self.pointer = Some(*pos);
                let hit = hit_test_template(reconciler, *pos);
                self.hovered = hit;
                let target = hit.and_then(|id| sense_ancestor(reconciler, id, Sense::MIDDLE));
                self.middle_press = target.map(|target| Press { target });
                target.is_some()
            }
            Event::PointerReleased { pos, button } if *button == PointerButton::Middle => {
                let Some(press) = self.middle_press.take() else {
                    return false;
                };
                self.pointer = Some(*pos);
                if clicks == 0 || !live_target(reconciler, press.target) {
                    return false;
                }
                let mut ctx = EventCtx::new(event, press.target, Some(*pos));
                ctx.modifiers = self.modifiers;
                ctx.clicks = clicks;
                handlers::dispatch(reconciler, EventKind::MiddleClick, &mut ctx)
            }
            Event::KeyReleased { key: Key::Space } => {
                let Some(press) = self.keyboard_press.take() else {
                    return false;
                };
                if press.focus != self.focused || !live_target(reconciler, press.target) {
                    return false;
                }
                let mut context = EventCtx::new(event, press.target, None);
                context.modifiers = self.modifiers;
                context.locate(reconciler);
                self.command_result = CommandResult::Handled;
                reconciler.node(press.target).is_some_and(|node| {
                    node.handlers.dispatch(EventKind::Activate, &mut context) > 0
                })
            }
            Event::KeyPressed { key: Key::Tab } | Event::KeyRepeated { key: Key::Tab } => {
                self.keyboard_press = None;
                self.cancel_selection(reconciler, now);
                if let Some((root, _)) = reconciler.input_menu() {
                    let outer = reconciler.dismiss_menu_chain_on_tab(root);
                    self.menu_focus_exit = Some((outer, !self.modifiers.shift));
                    self.command_result = CommandResult::Handled;
                    return true;
                }
                if self.route_editor_tab(reconciler, event) {
                    return true;
                }
                if self.modifiers.ctrl || self.modifiers.alt || self.modifiers.logo {
                    return false;
                }
                self.command_result = CommandResult::Handled;
                self.focus_visible = true;
                self.focus_step(reconciler, !self.modifiers.shift);
                true
            }
            Event::KeyPressed { key: Key::Escape } | Event::KeyRepeated { key: Key::Escape } => {
                if self.keyboard_press.take().is_some() {
                    self.command_result = CommandResult::Handled;
                    return true;
                }
                if self
                    .focused
                    .and_then(|node| reconciler.editor(node))
                    .and_then(|editor| editor.command_for_key(Key::Escape, self.modifiers))
                    == Some(EditorCommand::Composition)
                {
                    return self.route_shortcut(reconciler, event, Key::Escape);
                }
                if self.selecting.is_some() {
                    self.cancel_selection(reconciler, now);
                    self.command_result = CommandResult::Handled;
                    return true;
                }
                if self.drag.state().owner().is_some() || self.pressed.is_some() {
                    let transition = self.drag.cancel();
                    self.cancel_press(reconciler, now);
                    self.drag_target = None;
                    if let Some(transition) = transition {
                        self.deliver_drag(reconciler, event, transition);
                    }
                    self.command_result = CommandResult::Handled;
                    return true;
                }
                self.route_shortcut(reconciler, event, Key::Escape)
            }
            Event::KeyPressed { key } | Event::KeyRepeated { key } => {
                if *key != Key::Space {
                    self.keyboard_press = None;
                }
                self.cancel_selection(reconciler, now);
                let trace = std::env::var_os("UI_POINTER_TRACE").is_some();
                if trace {
                    eprintln!(
                        "[key] key={key:?} modifiers={:?} focused={:?} hovered={:?}",
                        self.modifiers, self.focused, self.hovered
                    );
                }
                if self.route_shortcut(reconciler, event, *key) {
                    return true;
                }
                let direction = match key {
                    Key::Left => Some(focus::Direction::Left),
                    Key::Right => Some(focus::Direction::Right),
                    Key::Up => Some(focus::Direction::Up),
                    Key::Down => Some(focus::Direction::Down),
                    _ => None,
                };
                if let Some(direction) = direction
                    && !self.modifiers.ctrl
                    && !self.modifiers.alt
                    && !self.modifiers.logo
                {
                    return self.focus_spatial(reconciler, direction);
                }
                false
            }
            _ => false,
        }
    }

    fn foreign_dnd(&mut self, reconciler: &Reconciler, dnd: &crate::input::dnd::DndEvent) -> bool {
        use crate::input::dnd::DndEvent;
        use crate::input::handlers::DropPhase;
        match dnd {
            DndEvent::Entered {
                pos,
                types,
                effects,
            } => {
                self.pointer = Some(*pos);
                let target = drop_target_for_types(reconciler, types, *pos);
                self.foreign = Some(ForeignDrag {
                    types: types.clone(),
                    effects: *effects,
                    target,
                });
                target.is_some_and(|target| {
                    self.deliver_drop(
                        reconciler,
                        target,
                        DropPhase::Entered {
                            types: types.clone(),
                            effects: *effects,
                        },
                        crate::input::handlers::EventKind::DropEntered,
                        &Event::Dnd(dnd.clone()),
                    )
                })
            }
            DndEvent::Over { pos } => {
                self.pointer = Some(*pos);
                let (previous, target, types, effects) = {
                    let Some(session) = self.foreign.as_mut() else {
                        return false;
                    };
                    let target = drop_target_for_types(reconciler, &session.types, *pos);
                    if target == session.target {
                        return false;
                    }
                    let previous = session.target;
                    session.target = target;
                    (previous, target, session.types.clone(), session.effects)
                };
                let event = Event::Dnd(dnd.clone());
                let mut handled = false;
                if let Some(previous) = previous {
                    handled |= self.deliver_drop(
                        reconciler,
                        previous,
                        DropPhase::Left,
                        crate::input::handlers::EventKind::DropLeft,
                        &event,
                    );
                }
                if let Some(target) = target {
                    handled |= self.deliver_drop(
                        reconciler,
                        target,
                        DropPhase::Entered { types, effects },
                        crate::input::handlers::EventKind::DropEntered,
                        &event,
                    );
                }
                handled
            }
            DndEvent::Left => {
                self.pointer = None;
                let Some(session) = self.foreign.take() else {
                    return false;
                };
                session.target.is_some_and(|target| {
                    self.deliver_drop(
                        reconciler,
                        target,
                        DropPhase::Left,
                        crate::input::handlers::EventKind::DropLeft,
                        &Event::Dnd(dnd.clone()),
                    )
                })
            }
            DndEvent::Dropped {
                pos,
                data,
                button,
                performer,
            } => {
                self.pointer = Some(*pos);
                self.foreign = None;
                let types: Vec<String> = data.types().map(str::to_owned).collect();
                let Some(target) = drop_target_for_types(reconciler, &types, *pos) else {
                    return false;
                };
                self.deliver_drop(
                    reconciler,
                    target,
                    DropPhase::Dropped(crate::input::dnd::DropReport {
                        data: data.clone(),
                        effect: data.preferred,
                        modifiers: self.modifiers,
                        button: *button,
                        performer: *performer,
                        foreign: true,
                        pos: *pos,
                    }),
                    crate::input::handlers::EventKind::Drop,
                    &Event::Dnd(dnd.clone()),
                )
            }
            DndEvent::Finished { outcome } => {
                let Some(source) = self.native_source.take() else {
                    return false;
                };
                let Some(node) = reconciler.node(source) else {
                    return false;
                };
                let phase = if outcome.is_some() {
                    DragPhase::Dropped {
                        target: None,
                        at: self.pointer.unwrap_or(Point::ZERO),
                        button: PointerButton::Primary,
                    }
                } else {
                    DragPhase::Cancelled
                };
                let event = Event::Dnd(dnd.clone());
                let mut ctx = EventCtx::new(&event, source, self.pointer);
                ctx.modifiers = self.modifiers;
                ctx.locate(reconciler);
                ctx.drag = Some(phase);
                node.handlers.dispatch(phase.kind(), &mut ctx) > 0
            }
        }
    }

    fn deliver_drop(
        &self,
        reconciler: &Reconciler,
        target: NodeId,
        phase: crate::input::handlers::DropPhase,
        kind: crate::input::handlers::EventKind,
        event: &Event,
    ) -> bool {
        let mut ctx = EventCtx::new(event, target, self.pointer);
        ctx.modifiers = self.modifiers;
        ctx.drop = Some(phase);
        ctx.locate(reconciler);
        handlers::dispatch(reconciler, kind, &mut ctx)
    }

    fn shortcut_candidates(&self, reconciler: &Reconciler, key: Key) -> Vec<ShortcutCandidate> {
        let mut candidates = Vec::new();
        if let Some(id) = self.focused
            && reconciler.accepts_input(id)
            && reconciler
                .editor(id)
                .and_then(|editor| editor.command_for_key(key, self.modifiers))
                == Some(EditorCommand::Composition)
        {
            candidates.push(ShortcutCandidate::Edit(id, EditorCommand::Composition));
        }
        let menu = reconciler.input_menu();
        let popup = (key == Key::Escape)
            .then(|| reconciler.top_input_popup_root())
            .flatten()
            .or(menu.map(|(root, _)| root));
        let mut current = self.focused;
        while let Some(id) = current {
            if popup.is_some_and(|root| !reconciler.element_within(id, root)) {
                break;
            }
            let Some(node) = reconciler.node(id) else {
                break;
            };
            let editor_command = (self.focused == Some(id))
                .then(|| reconciler.editor(id))
                .flatten()
                .and_then(|editor| editor.command_for_key(key, self.modifiers));
            if reconciler.accepts_input(id)
                && let Some(candidate) =
                    self.match_shortcuts(reconciler, key, std::iter::once(id), ShortcutScope::Node)
            {
                candidates.push(candidate);
            }
            if let Some(command) = editor_command
                && command != EditorCommand::Composition
            {
                candidates.push(ShortcutCandidate::Edit(id, command));
            }
            current = node.parent;
        }
        if let Some((root, navigation)) = menu
            && matches!(
                key,
                Key::Up
                    | Key::Down
                    | Key::Left
                    | Key::Right
                    | Key::Home
                    | Key::End
                    | Key::Enter
                    | Key::Space
                    | Key::Tab
            )
            && !self.modifiers.ctrl
            && !self.modifiers.alt
            && !self.modifiers.logo
            && (!self.modifiers.shift || key == Key::Tab)
        {
            candidates.push(ShortcutCandidate::Menu(root, navigation, key));
        }
        let mut focused_owners = Vec::new();
        let mut current = self.focused;
        while let Some(id) = current {
            if popup.is_some_and(|root| !reconciler.element_within(id, root)) {
                break;
            }
            let Some(node) = reconciler.node(id) else {
                break;
            };
            if let Some(candidate) =
                self.match_shortcuts(reconciler, key, std::iter::once(id), ShortcutScope::Window)
            {
                candidates.push(candidate);
            }
            focused_owners.push(id);
            current = node.parent;
        }
        if let Some(candidate) = self.match_shortcuts(
            reconciler,
            key,
            reconciler
                .nodes()
                .map(|node| node.id)
                .filter(|id| !focused_owners.contains(id))
                .filter(|id| popup.is_none_or(|root| reconciler.element_within(*id, root))),
            ShortcutScope::Window,
        ) {
            candidates.push(candidate);
        }
        if key == Key::Escape && popup.is_some() {
            candidates.push(ShortcutCandidate::DismissPopup);
        }
        if key == Key::Escape && popup.is_none() && self.can_exit_explicit_scope(reconciler) {
            candidates.push(ShortcutCandidate::ExitExplicitScope);
        }
        if let Some(candidate) = self.match_shortcuts(
            reconciler,
            key,
            reconciler.nodes().map(|node| node.id),
            ShortcutScope::Application,
        ) {
            candidates.push(candidate);
        }
        candidates
    }

    #[doc(hidden)]
    pub fn shortcut_chords(&self, reconciler: &Reconciler) -> Vec<KeyChord> {
        let mut chords = FastSet::default();
        let menu = reconciler.input_menu();
        let popup = (self.focused.is_some())
            .then(|| reconciler.top_input_popup_root())
            .flatten()
            .or(menu.map(|(root, _)| root));
        let mut current = self.focused;
        while let Some(id) = current {
            if popup.is_some_and(|root| !reconciler.element_within(id, root)) {
                break;
            }
            let Some(node) = reconciler.node(id) else {
                break;
            };
            for binding in &node.element.interaction.shortcuts {
                if binding.scope == ShortcutScope::Node && reconciler.accepts_input(id) {
                    chords.insert(binding.chord);
                }
            }
            current = node.parent;
        }
        for node in reconciler.nodes() {
            if !reconciler.accepts_input(node.id)
                || popup.is_some_and(|root| !reconciler.element_within(node.id, root))
            {
                continue;
            }
            for binding in &node.element.interaction.shortcuts {
                if binding.scope == ShortcutScope::Window {
                    chords.insert(binding.chord);
                }
            }
        }
        for node in reconciler.nodes() {
            if popup.is_some_and(|root| !reconciler.element_within(node.id, root)) {
                continue;
            }
            for binding in &node.element.interaction.shortcuts {
                if binding.scope == ShortcutScope::Application
                    && reconciler.accepts_application_command(node.id, binding.id)
                {
                    chords.insert(binding.chord);
                }
            }
        }
        chords.into_iter().collect()
    }

    fn match_shortcuts(
        &self,
        reconciler: &Reconciler,
        key: Key,
        owners: impl Iterator<Item = NodeId>,
        scope: ShortcutScope,
    ) -> Option<ShortcutCandidate> {
        let mut best: Option<(u32, ShortcutCandidate)> = None;
        for owner in owners {
            if scope != ShortcutScope::Application && !reconciler.accepts_input(owner) {
                continue;
            }
            let Some(node) = reconciler.node(owner) else {
                continue;
            };
            for binding in &node.element.interaction.shortcuts {
                if binding.scope != scope || !binding.chord.matches(key, self.modifiers) {
                    continue;
                }
                if scope == ShortcutScope::Application
                    && !reconciler.accepts_application_command(owner, binding.id)
                {
                    continue;
                }
                let freedom = binding.chord.freedom();
                match best {
                    None => {
                        best = Some((
                            freedom,
                            ShortcutCandidate::Binding(owner, binding.id, scope),
                        ))
                    }
                    Some((previous, _)) if freedom < previous => {
                        best = Some((
                            freedom,
                            ShortcutCandidate::Binding(owner, binding.id, scope),
                        ));
                    }
                    Some((previous, candidate)) if freedom == previous => {
                        let same = matches!(candidate,
                            ShortcutCandidate::Binding(node, command, _)
                                if node == owner && command == binding.id);
                        if !same {
                            best = Some((freedom, ShortcutCandidate::Ambiguous));
                        }
                    }
                    _ => {}
                }
            }
        }
        best.map(|(_, candidate)| candidate)
    }

    #[cfg(test)]
    fn resolve_shortcut(&self, reconciler: &Reconciler, key: Key) -> Option<(NodeId, ShortcutId)> {
        match self.shortcut_candidates(reconciler, key).first()? {
            ShortcutCandidate::Binding(owner, shortcut, _) => Some((*owner, *shortcut)),
            ShortcutCandidate::Ambiguous
            | ShortcutCandidate::Edit(..)
            | ShortcutCandidate::Menu(..)
            | ShortcutCandidate::DismissPopup
            | ShortcutCandidate::ExitExplicitScope => None,
        }
    }

    fn route_shortcut(&mut self, reconciler: &Reconciler, event: &Event, key: Key) -> bool {
        for candidate in self.shortcut_candidates(reconciler, key) {
            self.command_result = match candidate {
                ShortcutCandidate::Menu(root, navigation, key) => {
                    if key == Key::Tab {
                        let outer = reconciler.dismiss_menu_chain_on_tab(root);
                        self.menu_focus_exit = Some((outer, !self.modifiers.shift));
                    } else if key == Key::Left {
                        reconciler.close_menu_level(root);
                    } else if navigation == crate::view::MenuNavigation::Focus
                        && !(matches!(event, Event::KeyRepeated { .. })
                            && matches!(key, Key::Enter | Key::Space))
                    {
                        self.menu_navigate(reconciler, event, root, key);
                    }
                    self.focus_visible = true;
                    CommandResult::Handled
                }
                ShortcutCandidate::DismissPopup => {
                    if reconciler.dismiss_top_popup_on_escape() {
                        CommandResult::Handled
                    } else {
                        CommandResult::Continue
                    }
                }
                ShortcutCandidate::ExitExplicitScope => {
                    if self.exit_explicit_scope(reconciler) {
                        CommandResult::Handled
                    } else {
                        CommandResult::Continue
                    }
                }
                ShortcutCandidate::Binding(owner, shortcut, scope) => {
                    let result = self.fire_shortcut(reconciler, event, owner, shortcut, scope);
                    if scope == ShortcutScope::Node && result != CommandResult::Continue {
                        self.focus_visible = true;
                    }
                    result
                }
                ShortcutCandidate::Edit(owner, command) => {
                    self.run_editor_command(reconciler, key, owner, command)
                }
                ShortcutCandidate::Ambiguous => {
                    log::warn!(
                        "ambiguous keyboard binding: key={key:?} modifiers={:?}",
                        self.modifiers
                    );
                    CommandResult::Disabled
                }
            };
            if self.command_result != CommandResult::Continue {
                return true;
            }
        }
        false
    }

    /// Tab may only run the focused editor's own mapping, never a node or
    /// window binding that happens to use the same key.
    fn route_editor_tab(&mut self, reconciler: &Reconciler, event: &Event) -> bool {
        let Some(owner) = self.focused.filter(|id| reconciler.accepts_input(*id)) else {
            return false;
        };
        let Some(command) = reconciler
            .editor(owner)
            .and_then(|editor| editor.command_for_key(Key::Tab, self.modifiers))
        else {
            return false;
        };
        if command == EditorCommand::Composition {
            return self.route_shortcut(reconciler, event, Key::Tab);
        }
        self.command_result = self.run_editor_command(reconciler, Key::Tab, owner, command);
        self.command_result != CommandResult::Continue
    }

    fn run_editor_command(
        &mut self,
        reconciler: &Reconciler,
        key: Key,
        owner: NodeId,
        command: EditorCommand,
    ) -> CommandResult {
        let result = reconciler
            .editor(owner)
            .map_or(CommandResult::Continue, |editor| {
                editor.command_result(command)
            });
        if result == CommandResult::Handled {
            if let EditorCommand::MoveFocus { forward } = command {
                self.focus_visible = true;
                self.focus_step(reconciler, forward);
            } else {
                self.editor_command = Some((owner, command));
            }
        }
        if command == EditorCommand::Ambiguous {
            log::warn!(
                "ambiguous editor binding: key={key:?} modifiers={:?}",
                self.modifiers
            );
        }
        result
    }

    fn fire_shortcut(
        &mut self,
        reconciler: &Reconciler,
        platform: &Event,
        owner: NodeId,
        shortcut: ShortcutId,
        scope: ShortcutScope,
    ) -> CommandResult {
        let eligible = if scope == ShortcutScope::Application {
            reconciler.accepts_application_command(owner, shortcut)
        } else {
            reconciler.accepts_input(owner)
        };
        if !eligible {
            return CommandResult::Continue;
        }
        let Some(node) = reconciler.node(owner) else {
            return CommandResult::Continue;
        };
        if let Some(keys) = node.element.interaction.activation_keys
            && keys.shortcut == shortcut
        {
            if self.focused != Some(owner) {
                return CommandResult::Continue;
            }
            if matches!(platform, Event::KeyRepeated { .. }) {
                return CommandResult::Handled;
            }
            if matches!(platform, Event::KeyPressed { key: Key::Space }) && keys.space {
                if self.keyboard_press.is_none() {
                    self.keyboard_press = Some(KeyboardPress {
                        target: owner,
                        focus: self.focused,
                        keys,
                    });
                }
                return CommandResult::Handled;
            }
        }
        let mut context = EventCtx::new(platform, owner, self.pointer);
        context.modifiers = self.modifiers;
        context.locate(reconciler);
        context.shortcut = Some(shortcut);
        // A binding without a callback delivers through Cx::shortcut at the next build.
        context.set_command_result(CommandResult::Handled);
        node.handlers.dispatch(EventKind::Shortcut, &mut context);
        let result = if context.activation_claimed() {
            CommandResult::Handled
        } else {
            context.command_result()
        };
        if result == CommandResult::Handled {
            self.fired_shortcut = Some((owner, shortcut));
        }
        result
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
        self.deliver_drag_with_samples(reconciler, platform, transition, &[])
    }

    fn deliver_drag_with_samples(
        &mut self,
        reconciler: &Reconciler,
        platform: &Event,
        transition: DragEvent<NodeId>,
        samples: &[Point],
    ) -> bool {
        let owner = match transition {
            DragEvent::Started { on, .. }
            | DragEvent::Moved { on, .. }
            | DragEvent::Dropped { on, .. }
            | DragEvent::Cancelled { on } => on,
        };
        // A disabled source takes no new gesture input. Cancellation is cleanup,
        // so it still reaches the owner and lets it drop captured state.
        if !matches!(transition, DragEvent::Cancelled { .. }) && !reconciler.accepts_input(owner) {
            return false;
        }
        let Some(node) = reconciler.node(owner) else {
            return false;
        };
        let local_point =
            |point| crate::render::transform::template_point(reconciler, owner, point);
        let drop = match &transition {
            DragEvent::Dropped {
                target: Some(target),
                at,
                button,
                ..
            } => Some((*target, *at, *button)),
            _ => None,
        };
        let native = match &transition {
            DragEvent::Started { from, .. }
                if node.element.interaction.drag_out && node.element.interaction.drag.is_some() =>
            {
                Some((
                    (*node.element.interaction.drag.as_ref().expect("checked")).clone(),
                    Some(node.visual_rect()),
                    *from,
                ))
            }
            _ => None,
        };
        let phase = match transition {
            DragEvent::Started {
                from,
                local,
                button,
                ..
            } => {
                let local = match local_point(local) {
                    Some(local) => local,
                    None => return false,
                };
                if let Some((data, bounds, origin)) = native {
                    // The host owns the pointer for the whole gesture; the router keeps
                    // only the source to settle when the platform reports the outcome.
                    self.cancel_press(reconciler, self.input_time);
                    self.drag_target = None;
                    self.drag.reset();
                    self.native = Some(((*data).clone(), bounds, origin));
                    self.native_source = Some(owner);
                }
                DragPhase::Started {
                    from,
                    local,
                    button,
                }
            }
            DragEvent::Moved {
                delta, step, local, ..
            } => DragPhase::Moved {
                delta,
                step,
                local: match local_point(local) {
                    Some(local) => local,
                    None => return false,
                },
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
        ctx.modifiers = self.modifiers;
        ctx.locate(reconciler);
        ctx.coalesced = samples;
        // The target hears before the source does, and hears the same payload the
        // source carried. A foreign drag already goes through `foreign_dnd`; this is
        // the in-app half of the same drop contract.
        let mut delivered = false;
        if let Some((target, at, button)) = drop
            && let Some(data) = node.element.interaction.drag.clone()
        {
            let effect = data.negotiate(self.modifiers).unwrap_or(data.preferred);
            delivered = self.deliver_drop(
                reconciler,
                target,
                crate::input::handlers::DropPhase::Dropped(crate::input::dnd::DropReport {
                    data: (*data).clone(),
                    effect,
                    modifiers: self.modifiers,
                    button,
                    performer: crate::input::dnd::Performer::Target,
                    foreign: false,
                    pos: at,
                }),
                crate::input::handlers::EventKind::Drop,
                platform,
            );
        }
        ctx.drag = Some(phase);
        delivered | (node.handlers.dispatch(phase.kind(), &mut ctx) > 0)
    }
}

fn button_index(button: PointerButton) -> usize {
    match button {
        PointerButton::Primary => 0,
        PointerButton::Secondary => 1,
        PointerButton::Middle => 2,
    }
}

fn live_target(reconciler: &Reconciler, target: NodeId) -> bool {
    if !reconciler.accepts_input(target) {
        return false;
    }
    let mut current = Some(target);
    while let Some(id) = current {
        let Some(node) = reconciler.node(id) else {
            return false;
        };
        if Some(id) == reconciler.root() {
            return true;
        }
        current = node.parent;
    }
    false
}

enum PointerOwner {
    Selection(NodeId),
    Drag(NodeId),
}

fn pointer_owner(reconciler: &Reconciler, start: NodeId) -> Option<PointerOwner> {
    let mut current = Some(start);
    while let Some(id) = current {
        if !reconciler.accepts_input(id) {
            return None;
        }
        let node = reconciler.node(id)?;
        if reconciler.editor(id).is_some() {
            return Some(PointerOwner::Selection(id));
        }
        if node.element.interaction.sense.contains(Sense::DRAG) {
            return Some(PointerOwner::Drag(id));
        }
        current = node.parent;
    }
    None
}

/// The nearest ancestor-or-self of `start` that declared `sense`.
///
/// Used for the buttons that opt in through a sense bit rather than owning a
/// gesture: a row inside a right-clickable group hears the click through its group.
fn sense_ancestor(reconciler: &Reconciler, start: NodeId, sense: Sense) -> Option<NodeId> {
    let mut current = Some(start);
    while let Some(id) = current {
        if !reconciler.accepts_input(id) {
            return None;
        }
        let node = reconciler.node(id)?;
        if node.element.interaction.sense.contains(sense) {
            return Some(id);
        }
        current = node.parent;
    }
    None
}

fn pointer_focus_policy(reconciler: &Reconciler, hit: NodeId) -> crate::input::PointerFocus {
    let mut current = Some(hit);
    while let Some(target) = current {
        let Some(node) = reconciler.node(target) else {
            break;
        };
        if node.element.interaction.pointer_focus != crate::input::PointerFocus::Nearest {
            return node.element.interaction.pointer_focus;
        }
        current = node.parent;
    }
    crate::input::PointerFocus::Nearest
}

/// The nearest ancestor-or-self of the node under `pos` that takes the captured drag.
///
/// A drag carrying no payload is a gesture, not a data transfer: any drop target takes it.
fn drop_target_at(reconciler: &Reconciler, source: Option<NodeId>, pos: Point) -> Option<NodeId> {
    let payload = source
        .and_then(|source| reconciler.node(source))
        .and_then(|node| node.element.interaction.drag.clone());
    let mut current = hit_test_template(reconciler, pos);
    while let Some(id) = current {
        if !reconciler.accepts_input(id) {
            return None;
        }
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

/// The nearest ancestor-or-self of the node under `pos` that accepts one of `types`.
fn drop_target_for_types(reconciler: &Reconciler, types: &[String], pos: Point) -> Option<NodeId> {
    let mut current = hit_test_template(reconciler, pos);
    while let Some(id) = current {
        if !reconciler.accepts_input(id) {
            return None;
        }
        let node = reconciler.node(id)?;
        if node
            .element
            .interaction
            .accepts_drop(types.iter().map(String::as_str))
        {
            return Some(id);
        }
        current = node.parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::{Id, Interactive, NodeElement, Styled};
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::cx::Cx;
    use crate::foundation::geom::Size;
    use crate::input::dnd::DragData;
    use crate::input::handlers::DragPhase;
    use crate::input::shortcut::{KeyChord, ShortcutId};
    use crate::layout::engine::{BuiltinLayout, MonospaceMeasure};
    use crate::layout::{Constraints, LayoutEngine, SizeClass};
    use crate::reactive::anim::AnimStore;
    use crate::tree::attributes::ParentElement;
    use crate::tree::element::div;
    use crate::tree::template::{ElementId, ElementTree};
    use crate::view::{TestBuild, test_declaration};

    /// Two fixed boxes side by side, each logging its clicks.
    struct Pair {
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    test_declaration!(Pair);
    impl Pair {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().row().declare(cx, tree);
            let left = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::foundation::geom::Color::from_rgba8(40, 40, 40, 255))
                .sense(Sense::FOCUSABLE)
                .build(cx, tree);
            let right = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::foundation::geom::Color::from_rgba8(80, 80, 80, 255))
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

    type LaidOut = (Reconciler, NodeId, NodeId, Rc<RefCell<Vec<&'static str>>>);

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

    fn virtual_focus_id(index: usize) -> Id {
        Id::of(("virtual-focus", index))
    }

    fn laid_out_virtual() -> (Reconciler, NodeId, Vec<NodeId>) {
        use crate::layout::engine::LayoutStore;
        use crate::layout::taffy::TaffyLayout;

        struct Rows;
        impl crate::VirtualGeometry for Rows {
            fn extent(&self, viewport: Size) -> Result<Size, crate::ViewportBuildError> {
                Ok(Size::new(viewport.w, 200.0))
            }
            fn window(
                &self,
                viewport: crate::Rect,
                overscan: f32,
            ) -> Result<Vec<Id>, crate::ViewportBuildError> {
                let axis = crate::layout::virtual_axis::FixedAxis::new(10, 20.0, 0.0, 0.0, 0.0)
                    .map_err(|_| crate::ViewportBuildError::InvalidExtent)?;
                Ok(axis
                    .window(viewport.origin.y, viewport.size.h, overscan)
                    .map_err(|_| crate::ViewportBuildError::InvalidExtent)?
                    .realized
                    .map(Id::of)
                    .collect())
            }
            fn rectangle(&self, identity: Id, viewport: Size) -> Option<crate::Rect> {
                let index = (0..10usize).find(|index| Id::of(*index) == identity)?;
                Some(crate::Rect::new(0.0, index as f32 * 20.0, viewport.w, 20.0))
            }
            fn key(&self, index: usize) -> Option<Id> {
                (index < 10).then(|| Id::of(index))
            }
            fn position(&self, identity: Id) -> Option<crate::CollectionPosition> {
                (0..10usize)
                    .find(|index| Id::of(*index) == identity)
                    .map(|index| crate::CollectionPosition { index, count: 10 })
            }
        }

        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 100, 100, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        let build = Rc::new(
            |identity: Id, _: crate::VirtualConstraints| -> crate::view::View {
                div()
                    .node_id(virtual_focus_id(
                        (0..10usize)
                            .find(|index| Id::of(*index) == identity)
                            .unwrap_or_default(),
                    ))
                    .width(100.0)
                    .height(20.0)
                    .focusability(crate::input::Focusability::Sequential)
                    .into()
            },
        );
        let viewport = crate::VirtualViewport::new(Rc::new(Rows), build)
            .width(100.0)
            .height(100.0);
        reconciler.render(viewport, &mut cx);
        let root = reconciler.root().expect("virtual list declares a root");
        let constraints = Constraints::loose(Size::new(100.0, 100.0));
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut reconciler, root, constraints);
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        engine.solve(&mut reconciler, root, constraints);
        let nodes = (0..10)
            .filter_map(|index| LayoutStore::find_by_id(&reconciler, virtual_focus_id(index)))
            .collect();
        (reconciler, root, nodes)
    }

    fn laid_out_composite_virtual() -> (Reconciler, NodeId, NodeId, Vec<NodeId>) {
        use crate::layout::engine::LayoutStore;
        use crate::layout::taffy::TaffyLayout;

        struct Rows;
        impl crate::VirtualGeometry for Rows {
            fn extent(&self, viewport: Size) -> Result<Size, crate::ViewportBuildError> {
                Ok(Size::new(viewport.w, 200.0))
            }
            fn window(
                &self,
                viewport: crate::Rect,
                overscan: f32,
            ) -> Result<Vec<Id>, crate::ViewportBuildError> {
                let axis = crate::layout::virtual_axis::FixedAxis::new(10, 20.0, 0.0, 0.0, 0.0)
                    .map_err(|_| crate::ViewportBuildError::InvalidExtent)?;
                Ok(axis
                    .window(viewport.origin.y, viewport.size.h, overscan)
                    .map_err(|_| crate::ViewportBuildError::InvalidExtent)?
                    .realized
                    .map(Id::of)
                    .collect())
            }
            fn rectangle(&self, identity: Id, viewport: Size) -> Option<crate::Rect> {
                let index = (0..10usize).find(|index| Id::of(*index) == identity)?;
                Some(crate::Rect::new(0.0, index as f32 * 20.0, viewport.w, 20.0))
            }
            fn key(&self, index: usize) -> Option<Id> {
                (index < 10).then(|| Id::of(index))
            }
            fn position(&self, identity: Id) -> Option<crate::CollectionPosition> {
                (0..10usize)
                    .find(|index| Id::of(*index) == identity)
                    .map(|index| crate::CollectionPosition { index, count: 10 })
            }
        }

        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 100, 200, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        let build = Rc::new(
            |identity: Id, _: crate::VirtualConstraints| -> crate::view::View {
                div()
                    .node_id(virtual_focus_id(
                        (0..10usize)
                            .find(|index| Id::of(*index) == identity)
                            .unwrap_or_default(),
                    ))
                    .width(100.0)
                    .height(20.0)
                    .focusability(crate::input::Focusability::Sequential)
                    .into()
            },
        );
        let viewport = crate::VirtualViewport::new(Rc::new(Rows), build)
            .width(100.0)
            .height(100.0)
            .focus_mode(crate::CollectionFocusMode::Composite);
        let before = Id::of("composite-before");
        let after = Id::of("composite-after");
        let view = crate::View::column()
            .width(100.0)
            .height(200.0)
            .child(
                div()
                    .node_id(before)
                    .width(100.0)
                    .height(20.0)
                    .focusability(crate::input::Focusability::Sequential),
            )
            .child(viewport)
            .child(
                div()
                    .node_id(after)
                    .width(100.0)
                    .height(20.0)
                    .focusability(crate::input::Focusability::Sequential),
            );
        reconciler.render(view, &mut cx);
        let root = reconciler.root().expect("the scene declares a root");
        let constraints = Constraints::loose(Size::new(100.0, 200.0));
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(&mut reconciler, root, constraints);
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        engine.solve(&mut reconciler, root, constraints);
        let before = LayoutStore::find_by_id(&reconciler, before).expect("the before control");
        let after = LayoutStore::find_by_id(&reconciler, after).expect("the after control");
        let nodes = (0..10)
            .filter_map(|index| LayoutStore::find_by_id(&reconciler, virtual_focus_id(index)))
            .collect();
        (reconciler, before, after, nodes)
    }

    fn reveal_next_virtual_row(reconciler: &mut Reconciler, root: NodeId) {
        use crate::layout::engine::LayoutStore;
        use crate::layout::taffy::TaffyLayout;

        let operations = reconciler.take_scroll_operations();
        assert_eq!(operations.len(), 1, "one reveal is queued");
        let node = operations[0].resolve(reconciler).expect("the scroller");
        assert_eq!(node, root);
        let options = operations[0]
            .options(reconciler, node, Default::default())
            .expect("the next row has geometry");
        assert_eq!(options.y, Some(20.0), "the next row is revealed");
        LayoutStore::set_scroll(reconciler, root, Point::new(0.0, 20.0));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 100, 100, 0.0, 0.0, 1.0, None);
        assert!(reconciler.realize_viewports(&mut cx, 1.0, &[]).unwrap());
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        engine.solve(
            reconciler,
            root,
            Constraints::loose(Size::new(100.0, 100.0)),
        );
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

    #[derive(Clone, PartialEq)]
    struct RecordingIndication {
        configuration: usize,
        mounts: Rc<std::cell::Cell<usize>>,
        log: Rc<RefCell<Vec<(usize, usize, Interaction, f64)>>>,
    }

    impl crate::Indication for RecordingIndication {
        type State = usize;

        fn create_state(&self) -> Self::State {
            self.mounts.set(self.mounts.get() + 1);
            0
        }

        fn interact(&self, state: &mut Self::State, interaction: Interaction, now: f64) {
            *state += 1;
            self.log
                .borrow_mut()
                .push((self.configuration, *state, interaction, now));
        }
    }

    #[test]
    fn an_indication_observes_ordered_local_facts_and_retains_only_its_mount_state() {
        use crate::layout::taffy::TaffyLayout;
        use crate::{ElementRef, Keyed, NodeElement};

        let log = Rc::new(RefCell::new(Vec::new()));
        let mounts = Rc::new(std::cell::Cell::new(0));
        let policy = |configuration| RecordingIndication {
            configuration,
            mounts: mounts.clone(),
            log: log.clone(),
        };
        let reference = ElementRef::new();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let mut build = |tree: &mut Reconciler, configuration, key, disabled| {
            tree.render(
                div().padding(10.0).child(
                    div()
                        .key(key)
                        .bind(&reference)
                        .width(80.0)
                        .height(40.0)
                        .disabled(disabled)
                        .indication(policy(configuration))
                        .child(div().width(20.0).height(20.0)),
                ),
                &mut cx,
            );
            engine.solve(
                tree,
                tree.root().unwrap(),
                Constraints::loose(Size::new(400.0, 300.0)),
            );
        };
        let mut router = Router::new();
        build(&mut tree, 1, 0, false);
        let first_mount = tree.resolve(&reference).unwrap();
        let point = tree
            .node(first_mount)
            .unwrap()
            .element
            .state
            .visual_rect()
            .origin
            + Point::new(5.0, 6.0);
        router.handle(&tree, &press(point), 1.0);
        router.handle(&tree, &release(point), 1.01);
        assert_eq!(
            log.borrow().len(),
            2,
            "both facts must arrive before the next frame"
        );
        let first_press = match log.borrow()[0].2 {
            Interaction::PressStarted { press, origin } => {
                assert_eq!(origin, Point::new(5.0, 6.0));
                press
            }
            other => panic!("expected accepted press, got {other:?}"),
        };
        assert_eq!(
            log.borrow()[1],
            (
                1,
                2,
                Interaction::PressReleased { press: first_press },
                1.01
            )
        );

        router.handle(&tree, &press(point), 2.0);
        build(&mut tree, 2, 0, false);
        assert_eq!(tree.resolve(&reference).unwrap(), first_mount);
        router.handle(&tree, &release(point), 2.1);
        assert_eq!(mounts.get(), 1);
        assert_eq!((log.borrow()[3].0, log.borrow()[3].1), (2, 4));

        router.handle(&tree, &press(point), 3.0);
        build(&mut tree, 2, 0, true);
        router.settle_interactions(&tree, 3.1);
        assert_eq!(log.borrow().len(), 6, "disabling must cancel a live press");
        assert!(matches!(
            log.borrow()[5].2,
            Interaction::PressCancelled { .. }
        ));
        assert_eq!(log.borrow()[5].3, 3.1);
        router.handle(&tree, &release(point), 3.2);
        router.handle(&tree, &press(point), 3.3);
        assert_eq!(log.borrow().len(), 6);

        build(&mut tree, 2, 0, false);
        router.handle(&tree, &press(point), 4.0);
        build(&mut tree, 3, 1, false);
        assert_eq!(
            log.borrow().len(),
            8,
            "retiring an owner must cancel before it disappears"
        );
        assert!(matches!(
            log.borrow()[7].2,
            Interaction::PressCancelled { .. }
        ));
        assert_ne!(tree.resolve(&reference).unwrap(), first_mount);
        router.handle(&tree, &release(point), 4.1);
        assert_eq!(log.borrow().len(), 8);
        router.handle(&tree, &press(point), 5.0);
        router.cancel_press(&tree, 5.01);
        assert_eq!(mounts.get(), 2);
        assert_eq!((log.borrow()[8].0, log.borrow()[8].1), (3, 1));
        assert!(matches!(
            log.borrow()[9].2,
            Interaction::PressCancelled { .. }
        ));
        assert_eq!(log.borrow()[9].3, 5.01);
        router.handle(&tree, &press(point), 6.0);
        router.handle(&tree, &press(point), 6.1);
        let previous_press = match log.borrow()[10].2 {
            Interaction::PressStarted { press, .. } => press,
            other => panic!("expected press, got {other:?}"),
        };
        assert_eq!(
            log.borrow()[11].2,
            Interaction::PressCancelled {
                press: previous_press
            }
        );
        assert!(
            matches!(log.borrow()[12].2, Interaction::PressStarted { press, .. } if press != previous_press)
        );
        tree.node(tree.resolve(&reference).unwrap())
            .unwrap()
            .element
            .state
            .indication
            .interact(
                Interaction::PressReleased {
                    press: previous_press,
                },
                6.15,
            );
        assert_eq!(
            log.borrow().len(),
            13,
            "a stale release cannot end the replacement press"
        );
        router.handle(&tree, &Event::PointerCancelled, 6.2);
        assert!(matches!(
            log.borrow()[13].2,
            Interaction::PressCancelled { .. }
        ));
        router.handle(&tree, &release(point), 6.3);
        assert_eq!(log.borrow().len(), 14);
    }

    #[test]
    fn completion_popup_retains_pointer_focus_without_changing_ordinary_popup_policy() {
        use crate::input::Focusability;
        use crate::layout::taffy::TaffyLayout;
        use crate::tree::attributes::{NodeElement, ParentElement};
        use crate::tree::reference::ElementRef;
        use crate::view::{InitialFocus, Popup};

        let editor = ElementRef::new();
        let candidate = ElementRef::new();
        let clicks = Rc::new(RefCell::new(0));
        let dismissed = Rc::new(RefCell::new(0));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let mut router = Router::new();
        for retain in [true, false] {
            let clicked = clicks.clone();
            let dismissal = dismissed.clone();
            tree.render(
                div()
                    .child(
                        div()
                            .bind(&editor)
                            .width(80.0)
                            .height(20.0)
                            .focusability(Focusability::Sequential),
                    )
                    .child(
                        Popup::new(&editor)
                            .initial_focus(InitialFocus::None)
                            .retain_pointer_focus(retain)
                            .dismiss_on_anchor_press(!retain)
                            .on_dismiss(crate::view::Callback::new(move |_| {
                                *dismissal.borrow_mut() += 1;
                            }))
                            .width(80.0)
                            .height(40.0)
                            .child(
                                div()
                                    .bind(&candidate)
                                    .width(80.0)
                                    .height(40.0)
                                    .on(EventKind::Click, move |_| *clicked.borrow_mut() += 1),
                            ),
                    ),
                &mut cx,
            );
            let root = tree.root().unwrap();
            engine.solve(&mut tree, root, Constraints::loose(Size::new(400.0, 300.0)));
            tree.refresh_popup_anchors();
            router.settle_focus(&tree, []);
            let owner = tree.resolve(&editor).unwrap();
            router.focus(&tree, owner);
            let point = tree
                .node(tree.resolve(&candidate).unwrap())
                .unwrap()
                .visual_rect()
                .center();
            router.handle(&tree, &press(point), 0.0);
            assert_eq!(
                router.focused(),
                retain.then_some(owner),
                "focus policy applies at press before any rebuild or click handler"
            );
            router.settle_focus(&tree, []);
            router.handle(&tree, &release(point), 0.1);
            let anchor_point = tree.node(owner).unwrap().visual_rect().center();
            router.handle(&tree, &press(anchor_point), 0.2);
            router.handle(&tree, &release(anchor_point), 0.3);
        }
        assert_eq!(
            *clicks.borrow(),
            2,
            "focus retention does not suppress option activation"
        );
        assert_eq!(
            *dismissed.borrow(),
            1,
            "only an ordinary popup treats its input anchor as outside"
        );
    }

    #[test]
    fn popup_focus_uses_activation_history_and_respects_explicit_entry() {
        use crate::input::Focusability;
        use crate::layout::taffy::TaffyLayout;
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::tree::reference::ElementRef;
        use crate::view::{InitialFocus, Popup};

        let outside = ElementRef::new();
        let popup = ElementRef::new();
        let first = ElementRef::new();
        let second = ElementRef::new();
        let nested = ElementRef::new();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let mut build = |reconciler: &mut Reconciler,
                         open,
                         modal,
                         contents,
                         child,
                         anchor,
                         initial: Option<InitialFocus>,
                         disabled| {
            let element = |reference: &ElementRef| {
                div()
                    .bind(reference)
                    .width(30.0)
                    .height(20.0)
                    .focusability(Focusability::Sequential)
            };
            let mut surface = Popup::new(Point::new(anchor, 40.0))
                .key("popup")
                .bind(&popup)
                .width(100.0)
                .height(100.0)
                .modal(modal)
                .child_if(contents, || element(&first))
                .child_if(contents, || element(&second))
                .child_if(child, || {
                    Popup::new(Point::new(250.0, 40.0))
                        .key("nested")
                        .bind(&nested)
                        .width(40.0)
                        .height(40.0)
                });
            if let Some(initial) = initial {
                surface = surface.initial_focus(initial);
            }
            if disabled {
                surface = surface.focusability(Focusability::None);
            }
            reconciler.render(
                div().child(element(&outside)).child_if(open, || surface),
                &mut cx,
            );
            let root = reconciler.root().unwrap();
            engine.solve(
                reconciler,
                root,
                Constraints::loose(Size::new(400.0, 300.0)),
            );
            reconciler.refresh_popup_anchors();
        };
        let mut router = Router::new();
        build(&mut tree, false, false, false, false, 100.0, None, false);
        let outside_id = tree.resolve(&outside).unwrap();
        router.focus(&tree, outside_id);
        build(&mut tree, true, false, false, false, 100.0, None, false);
        router.settle_focus(&tree, []);
        assert_eq!(
            router.focused(),
            Some(outside_id),
            "modeless entry is passive"
        );
        build(&mut tree, false, false, false, false, 100.0, None, false);
        router.settle_focus(&tree, []);
        build(&mut tree, true, true, false, false, 100.0, None, false);
        router.settle_focus(&tree, []);
        assert_eq!(
            router.focused(),
            Some(tree.resolve(&popup).unwrap()),
            "empty modal uses its real root"
        );
        assert!(!router.focus(&tree, outside_id));
        build(&mut tree, false, false, false, false, 100.0, None, false);
        router.settle_focus(&tree, []);
        assert_eq!(
            router.focused(),
            Some(outside_id),
            "shared history restores the previous mount"
        );
        build(&mut tree, true, true, true, true, 100.0, None, false);
        router.settle_focus(&tree, []);
        let first_id = tree.resolve(&first).unwrap();
        let second_id = tree.resolve(&second).unwrap();
        assert_eq!(router.focused(), Some(first_id));
        router.handle(&tree, &Event::KeyPressed { key: Key::Tab }, 0.0);
        assert_eq!(router.focused(), Some(second_id));
        router.handle(&tree, &Event::KeyPressed { key: Key::Tab }, 0.0);
        assert_eq!(
            router.focused(),
            Some(first_id),
            "modal reuses scope looping"
        );
        build(
            &mut tree,
            true,
            true,
            true,
            true,
            100.0,
            Some(InitialFocus::Target(second.clone())),
            false,
        );
        router.settle_focus(&tree, []);
        assert_eq!(
            router.focused(),
            Some(first_id),
            "policy edits do not replay entry"
        );
        build(
            &mut tree,
            true,
            true,
            true,
            true,
            120.0,
            Some(InitialFocus::Target(second.clone())),
            false,
        );
        router.settle_focus(&tree, []);
        assert_eq!(tree.resolve(&first).unwrap(), first_id);
        assert_eq!(
            router.focused(),
            Some(second_id),
            "new anchor renews focus activation without remounting elements"
        );
        build(&mut tree, false, false, false, false, 100.0, None, false);
        router.settle_focus(&tree, []);
        assert_eq!(
            router.focused(),
            Some(outside_id),
            "renewal does not capture a stale self-return"
        );
        for initial in [
            Some(InitialFocus::None),
            Some(InitialFocus::Target(outside.clone())),
        ] {
            build(&mut tree, true, true, true, false, 100.0, initial, false);
            router.settle_focus(&tree, []);
            assert_eq!(
                router.focused(),
                None,
                "explicit absent/invalid entry does not select an unrelated field"
            );
            build(&mut tree, false, false, false, false, 100.0, None, false);
            router.settle_focus(&tree, []);
            router.focus(&tree, outside_id);
        }
        build(&mut tree, true, true, false, false, 100.0, None, true);
        router.settle_focus(&tree, []);
        assert_eq!(
            router.focused(),
            None,
            "explicit root None overrides the modal default"
        );
        assert!(!router.focus(&tree, outside_id));
    }

    #[test]
    fn a_tooltip_preserves_focus_and_pointer_input_but_owns_one_escape() {
        use crate::layout::taffy::TaffyLayout;
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::tree::reference::ElementRef;
        use crate::view::{Callback, Popup};

        let trigger = ElementRef::new();
        let tooltip_child = ElementRef::new();
        let reasons = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        tree.set_panel_surfaces(true);
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let mut build = |tree: &mut Reconciler, tooltip_open| {
            let lower = Rc::clone(&reasons);
            let upper = Rc::clone(&reasons);
            tree.render(
                div().child(
                    Popup::new(Point::new(0.0, 0.0))
                        .key("panel")
                        .width(100.0)
                        .height(100.0)
                        .on_dismiss(Callback::new(move |_| lower.borrow_mut().push("panel")))
                        .child(
                            div()
                                .bind(&trigger)
                                .width(100.0)
                                .height(100.0)
                                .sense(Sense::FOCUSABLE),
                        )
                        .child_if(tooltip_open, || {
                            Popup::tooltip(Point::new(0.0, 0.0))
                                .key("tooltip")
                                .presentation(crate::layout::Presentation::Platform)
                                .width(80.0)
                                .height(80.0)
                                .on_dismiss(Callback::new(move |_| {
                                    upper.borrow_mut().push("tooltip")
                                }))
                                .child(
                                    div()
                                        .bind(&tooltip_child)
                                        .width(80.0)
                                        .height(80.0)
                                        .sense(Sense::FOCUSABLE)
                                        .application_shortcut(
                                            KeyChord::new(Key::Function(1), Modifiers::NONE),
                                            ShortcutId("tooltip.command"),
                                        ),
                                )
                        }),
                ),
                &mut cx,
            );
            let root = tree.root().unwrap();
            engine.solve(tree, root, Constraints::loose(Size::new(400.0, 300.0)));
            tree.refresh_popup_anchors();
        };
        let mut router = Router::new();
        build(&mut tree, false);
        let trigger_id = tree.resolve(&trigger).unwrap();
        assert!(router.focus(&tree, trigger_id));
        build(&mut tree, true);
        assert!(
            tree.platform_panels()
                .iter()
                .all(|panel| !panel.interactive),
            "a tooltip cannot acquire a native popup grab"
        );
        let child = tree.resolve(&tooltip_child).unwrap();
        router.settle_focus(&tree, [child]);
        assert_eq!(router.focused(), Some(trigger_id));
        assert!(!router.focus(&tree, child));
        assert_eq!(
            hit_test_template(&tree, Point::new(20.0, 20.0)),
            Some(trigger_id)
        );
        router.handle(
            &tree,
            &Event::KeyPressed {
                key: Key::Function(1),
            },
            0.0,
        );
        assert_eq!(router.take_shortcut(), None);
        assert!(!tree.dismiss_top_popup_on_outside_press(Some(trigger_id)));
        assert!(reasons.borrow().is_empty());
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.0);
        assert_eq!(&*reasons.borrow(), &["tooltip"]);
        assert_eq!(router.focused(), Some(trigger_id));
        build(&mut tree, false);
        router.settle_focus(&tree, []);
        assert_eq!(router.focused(), Some(trigger_id));
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.0);
        assert_eq!(&*reasons.borrow(), &["tooltip", "panel"]);
    }

    #[test]
    fn application_commands_cross_only_explicit_modal_boundaries_after_local_commands() {
        use crate::layout::taffy::TaffyLayout;
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::tree::reference::ElementRef;
        use crate::view::{Callback, Popup};

        let command = ShortcutId("application.help");
        let local = ShortcutId("dialog.help");
        let background = ElementRef::new();
        let inner = ElementRef::new();
        let decision = Rc::new(std::cell::Cell::new(CommandResult::Continue));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let dismissed = Rc::new(std::cell::Cell::new(0));
        let mut build = |tree: &mut Reconciler,
                         outer_allows: bool,
                         inner_allows: bool,
                         disabled: bool,
                         visible: bool| {
            let decision = Rc::clone(&decision);
            let dismissed = Rc::clone(&dismissed);
            let chord = KeyChord::new(Key::Function(1), Modifiers::NONE);
            tree.render(
                div()
                    .child(
                        div()
                            .bind(&background)
                            .disabled(disabled)
                            .visible(visible)
                            .application_shortcut(chord, command)
                            .application_shortcut(
                                KeyChord::new(Key::Escape, Modifiers::NONE),
                                command,
                            )
                            .window_shortcut(chord, ShortcutId("background.window")),
                    )
                    .child(
                        Popup::centered()
                            .key("outer")
                            .modal(true)
                            .allow_application_commands(outer_allows.then_some(command))
                            .child(
                                Popup::centered()
                                    .key("inner")
                                    .modal(true)
                                    .allow_application_commands(inner_allows.then_some(command))
                                    .on_dismiss(Callback::new(move |_| {
                                        dismissed.set(dismissed.get() + 1)
                                    }))
                                    .child(
                                        div()
                                            .bind(&inner)
                                            .sense(Sense::FOCUSABLE)
                                            .shortcut(chord, local)
                                            .on(EventKind::Shortcut, move |cx| {
                                                cx.set_command_result(decision.get())
                                            }),
                                    ),
                            ),
                    ),
                &mut cx,
            );
            let root = tree.root().unwrap();
            engine.solve(tree, root, Constraints::loose(Size::new(400.0, 300.0)));
            tree.refresh_popup_anchors();
        };
        let event = Event::KeyPressed {
            key: Key::Function(1),
        };
        let mut router = Router::new();
        for (outer_allows, inner_allows) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            build(&mut tree, outer_allows, inner_allows, false, true);
            router.settle_focus(&tree, []);
            router.handle(&tree, &event, 0.0);
            assert_eq!(
                router.take_shortcut(),
                (outer_allows && inner_allows)
                    .then(|| (tree.resolve(&background).unwrap(), command)),
                "each crossed modal boundary must permit the application command"
            );
        }
        for result in [CommandResult::Handled, CommandResult::Disabled] {
            decision.set(result);
            router.handle(&tree, &event, 0.0);
            assert_eq!(router.command_result(), result);
            assert_eq!(
                router.take_shortcut(),
                (result == CommandResult::Handled).then(|| (tree.resolve(&inner).unwrap(), local))
            );
        }
        decision.set(CommandResult::Continue);
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.0);
        assert_eq!(dismissed.get(), 1);
        assert_eq!(
            router.take_shortcut(),
            None,
            "cancellation ends before the application tier"
        );
        for (disabled, visible) in [(true, true), (false, false)] {
            build(&mut tree, true, true, disabled, visible);
            router.handle(&tree, &event, 0.0);
            assert_eq!(
                router.take_shortcut(),
                None,
                "modal permission cannot enable a disabled or hidden owner"
            );
        }
        tree.render(
            div()
                .bind(&background)
                .application_shortcut(KeyChord::new(Key::Function(1), Modifiers::NONE), command),
            &mut cx,
        );
        router.settle_focus(&tree, []);
        router.handle(&tree, &event, 0.0);
        assert_eq!(
            router.take_shortcut(),
            Some((tree.resolve(&background).unwrap(), command)),
            "without a modal no allowlist is needed"
        );
    }

    #[test]
    fn escape_targets_only_the_highest_popup_and_disabled_dismissal_still_consumes() {
        use crate::layout::taffy::TaffyLayout;
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::tree::reference::ElementRef;
        use crate::view::{Callback, Popup, PopupDismissReason};

        let lower_ref = ElementRef::new();
        let upper_ref = ElementRef::new();
        let focused_command = Rc::new(std::cell::Cell::new(CommandResult::Continue));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let reasons = Rc::new(RefCell::new(Vec::new()));
        let mut build =
            |tree: &mut Reconciler, lower_open, upper_open, lower_escape, upper_escape| {
                let lower_reason = Rc::clone(&reasons);
                let upper_reason = Rc::clone(&reasons);
                let decision = Rc::clone(&focused_command);
                let lower = Popup::new(Point::new(40.0, 40.0))
                    .key("lower")
                    .bind(&lower_ref)
                    .width(80.0)
                    .height(50.0)
                    .sense(Sense::FOCUSABLE)
                    .shortcut(
                        KeyChord::new(Key::Escape, Modifiers::NONE),
                        ShortcutId("lower-command"),
                    )
                    .dismiss_on_escape(lower_escape)
                    .on_dismiss(Callback::new(move |reason| {
                        assert_eq!(reason, PopupDismissReason::Escape);
                        lower_reason.borrow_mut().push("lower");
                    }));
                let upper = Popup::new(Point::new(160.0, 40.0))
                    .key("upper")
                    .bind(&upper_ref)
                    .width(80.0)
                    .height(50.0)
                    .sense(Sense::FOCUSABLE)
                    .shortcut(
                        KeyChord::new(Key::Escape, Modifiers::NONE),
                        ShortcutId("upper-command"),
                    )
                    .window_shortcut(
                        KeyChord::new(Key::Escape, Modifiers::NONE),
                        ShortcutId("upper-window"),
                    )
                    .on(EventKind::Shortcut, move |context| {
                        context.set_command_result(decision.get())
                    })
                    .dismiss_on_escape(upper_escape)
                    .on_dismiss(Callback::new(move |reason| {
                        assert_eq!(reason, PopupDismissReason::Escape);
                        upper_reason.borrow_mut().push("upper");
                    }));
                tree.render(
                    div()
                        .window_shortcut(
                            KeyChord::new(Key::Escape, Modifiers::NONE),
                            ShortcutId("underlying-window"),
                        )
                        .child_if(lower_open, || lower)
                        .child_if(upper_open, || upper),
                    &mut cx,
                );
                let root = tree.root().unwrap();
                engine.solve(tree, root, Constraints::loose(Size::new(400.0, 300.0)));
                tree.refresh_popup_anchors();
            };
        let mut router = Router::new();
        build(&mut tree, true, true, true, true);
        assert!(router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.1));
        assert_eq!(&*reasons.borrow(), &["upper"]);
        assert_eq!(router.take_shortcut(), None);
        assert_eq!(router.command_result(), CommandResult::Handled);

        reasons.borrow_mut().clear();
        let upper = tree.resolve(&upper_ref).unwrap();
        focused_command.set(CommandResult::Handled);
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.105);
        assert_eq!(
            router.take_shortcut(),
            Some((upper, ShortcutId("upper-window")))
        );
        assert!(reasons.borrow().is_empty());
        assert!(router.focus(&tree, upper));
        focused_command.set(CommandResult::Handled);
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.11);
        assert_eq!(
            router.take_shortcut(),
            Some((upper, ShortcutId("upper-command")))
        );
        assert!(reasons.borrow().is_empty());
        focused_command.set(CommandResult::Disabled);
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.12);
        assert_eq!(router.command_result(), CommandResult::Disabled);
        assert!(reasons.borrow().is_empty());
        focused_command.set(CommandResult::Continue);
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.13);
        assert_eq!(&*reasons.borrow(), &["upper"]);
        reasons.borrow_mut().clear();
        let lower = tree.resolve(&lower_ref).unwrap();
        assert!(router.focus(&tree, lower));
        router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.14);
        assert_eq!(
            &*reasons.borrow(),
            &["upper"],
            "an underlying focus cannot take top-layer cancellation"
        );
        assert_eq!(router.take_shortcut(), None);

        reasons.borrow_mut().clear();
        build(&mut tree, true, true, true, false);
        assert!(router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.2));
        assert!(
            reasons.borrow().is_empty(),
            "disabled dismissal consumes without falling through"
        );

        reasons.borrow_mut().clear();
        build(&mut tree, true, false, true, true);
        router.request_focus(&tree, None, false);
        assert!(router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.3));
        assert_eq!(&*reasons.borrow(), &["lower"]);

        reasons.borrow_mut().clear();
        build(&mut tree, false, false, true, true);
        assert!(router.handle(&tree, &Event::KeyPressed { key: Key::Escape }, 0.4));
        assert_eq!(
            router.take_shortcut().map(|(_, id)| id),
            Some(ShortcutId("underlying-window"))
        );
        assert!(reasons.borrow().is_empty());
    }

    #[test]
    fn committed_text_follows_focus_and_preserves_editor_and_modifier_ownership() {
        use crate::{ElementRef, Focusability, NodeElement, ParentElement};
        let control = ElementRef::new();
        let editor = ElementRef::new();
        let deliveries = Rc::new(RefCell::new(Vec::new()));
        let recorded = deliveries.clone();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        tree.render(
            crate::div()
                .column()
                .child(
                    crate::div()
                        .bind(&control)
                        .focusability(Focusability::Sequential)
                        .width(100.0)
                        .height(30.0)
                        .on(EventKind::Text, move |event| {
                            recorded.borrow_mut().push(event.time);
                            event.stop();
                        }),
                )
                .child(
                    crate::TextInput::new()
                        .bind(&editor)
                        .width(100.0)
                        .height(30.0),
                ),
            &mut cx,
        );
        let root = tree.root().unwrap();
        BuiltinLayout::new(MonospaceMeasure::default()).solve(
            &mut tree,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let mut router = Router::new();
        assert!(router.focus(&tree, tree.resolve(&control).unwrap()));
        assert!(router.handle(&tree, &Event::Text("a".into()), 3.0));
        assert_eq!(&*deliveries.borrow(), &[3.0]);
        router.handle(
            &tree,
            &Event::Modifiers(Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            }),
            4.0,
        );
        assert!(!router.handle(&tree, &Event::Text("a".into()), 4.0));
        router.handle(&tree, &Event::Modifiers(Modifiers::NONE), 5.0);
        assert!(router.focus(&tree, tree.resolve(&editor).unwrap()));
        assert!(!router.handle(&tree, &Event::Text("输入".into()), 5.0));
        assert_eq!(
            &*deliveries.borrow(),
            &[3.0],
            "text input is never forwarded to a stale focused control"
        );
    }

    #[test]
    fn menu_text_respects_editor_ownership_modifiers_and_injected_time() {
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::view::Popup;
        let editor = crate::ElementRef::new();
        let menu = crate::ElementRef::new();
        let times = Rc::new(RefCell::new(Vec::new()));
        let recorded = times.clone();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        tree.render(
            Popup::menu(Point::new(0.0, 0.0))
                .key("menu")
                .bind(&menu)
                .menu_navigation(crate::view::MenuNavigation::ActiveItem)
                .on(EventKind::MenuText, move |event| {
                    recorded.borrow_mut().push(event.time);
                    event.stop();
                })
                .child(
                    crate::TextInput::new()
                        .bind(&editor)
                        .width(100.0)
                        .height(30.0),
                ),
            &mut cx,
        );
        let root = tree.root().unwrap();
        BuiltinLayout::new(MonospaceMeasure::default()).solve(
            &mut tree,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        tree.refresh_popup_anchors();
        let mut router = Router::new();
        router.settle_focus(&tree, []);
        assert!(router.focus(&tree, tree.resolve(&editor).unwrap()));
        assert!(!router.handle(&tree, &Event::Text("input".into()), 4.0));
        assert!(
            times.borrow().is_empty(),
            "an editor owns ordinary and IME-committed text"
        );
        assert!(router.focus(&tree, tree.resolve(&menu).unwrap()));
        router.handle(
            &tree,
            &Event::Modifiers(Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            }),
            5.0,
        );
        assert!(!router.handle(&tree, &Event::Text("a".into()), 5.0));
        router.handle(&tree, &Event::Modifiers(Modifiers::NONE), 6.0);
        assert!(router.handle(&tree, &Event::Text("a".into()), 6.0));
        assert_eq!(&*times.borrow(), &[6.0]);
    }

    #[test]
    fn a_menu_chain_keeps_parent_clicks_and_dismisses_together_outside() {
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::view::{Callback, Popup};
        let parent = crate::ElementRef::new();
        let child = crate::ElementRef::new();
        let reasons = Rc::new(RefCell::new(Vec::new()));
        let outer = reasons.clone();
        let inner = reasons.clone();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        tree.render(
            Popup::menu(Point::new(0.0, 0.0))
                .key("menu")
                .bind(&parent)
                .on_dismiss(Callback::new(move |_| outer.borrow_mut().push("outer")))
                .child(
                    Popup::menu(Point::new(100.0, 0.0))
                        .key("child")
                        .bind(&child)
                        .on_dismiss(Callback::new(move |_| inner.borrow_mut().push("inner"))),
                ),
            &mut cx,
        );
        assert!(
            !tree.dismiss_top_popup_on_outside_press(Some(tree.resolve(&parent).unwrap())),
            "a parent row remains an actionable member of the same menu chain"
        );
        assert!(reasons.borrow().is_empty());
        assert!(tree.dismiss_top_popup_on_outside_press(None));
        assert_eq!(
            &*reasons.borrow(),
            &["outer"],
            "an outside press dismisses the whole chain once"
        );
    }

    #[test]
    fn outside_press_dismisses_only_the_highest_popup_and_never_replays_below() {
        use crate::layout::taffy::TaffyLayout;
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::tree::reference::ElementRef;
        use crate::view::{Callback, Popup, PopupDismissReason};

        let lower_ref = ElementRef::new();
        let upper_ref = ElementRef::new();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let reasons = Rc::new(RefCell::new(Vec::new()));
        let clicks = Rc::new(RefCell::new(0u32));
        let mut build =
            |tree: &mut Reconciler, lower_open, upper_open, lower_outside, upper_outside| {
                let lower_reason = Rc::clone(&reasons);
                let upper_reason = Rc::clone(&reasons);
                let click = Rc::clone(&clicks);
                let lower = Popup::new(Point::new(40.0, 40.0))
                    .key("lower")
                    .bind(&lower_ref)
                    .width(80.0)
                    .height(50.0)
                    .dismiss_on_outside_press(lower_outside)
                    .on_dismiss(Callback::new(move |reason| {
                        assert_eq!(reason, PopupDismissReason::OutsidePress);
                        lower_reason.borrow_mut().push("lower");
                    }));
                let upper = Popup::new(Point::new(160.0, 40.0))
                    .key("upper")
                    .bind(&upper_ref)
                    .width(80.0)
                    .height(50.0)
                    .dismiss_on_outside_press(upper_outside)
                    .on_dismiss(Callback::new(move |reason| {
                        assert_eq!(reason, PopupDismissReason::OutsidePress);
                        upper_reason.borrow_mut().push("upper");
                    }));
                tree.render(
                    div()
                        .child(
                            div()
                                .key("background")
                                .width(400.0)
                                .height(300.0)
                                .sense(Sense::CLICK)
                                .on(EventKind::Click, move |_| *click.borrow_mut() += 1),
                        )
                        .child_if(lower_open, || lower)
                        .child_if(upper_open, || upper),
                    &mut cx,
                );
                let root = tree.root().unwrap();
                engine.solve(tree, root, Constraints::loose(Size::new(400.0, 300.0)));
                tree.refresh_popup_anchors();
            };
        let mut router = Router::new();

        build(&mut tree, true, true, true, true);
        assert!(router.handle(&tree, &press(Point::new(350.0, 250.0)), 0.1));
        assert_eq!(&*reasons.borrow(), &["upper"]);
        router.handle(&tree, &release(Point::new(350.0, 250.0)), 0.12);
        assert_eq!(
            *clicks.borrow(),
            0,
            "the dismissing press is not replayed on the covered control"
        );

        reasons.borrow_mut().clear();
        build(&mut tree, true, true, true, true);
        assert!(!router.handle(&tree, &press(Point::new(170.0, 50.0)), 0.2));
        assert!(
            reasons.borrow().is_empty(),
            "a press inside the highest popup is not an outside press"
        );

        reasons.borrow_mut().clear();
        build(&mut tree, true, true, true, true);
        assert!(router.handle(&tree, &press(Point::new(50.0, 50.0)), 0.3));
        assert_eq!(
            &*reasons.borrow(),
            &["upper"],
            "a sibling lower popup is still outside the highest one"
        );

        reasons.borrow_mut().clear();
        build(&mut tree, true, true, true, false);
        assert!(!router.handle(&tree, &press(Point::new(350.0, 250.0)), 0.4));
        assert!(
            reasons.borrow().is_empty(),
            "disabled outside-press dismissal leaves the press to ordinary routing"
        );
        router.handle(&tree, &release(Point::new(350.0, 250.0)), 0.42);
        assert_eq!(
            *clicks.borrow(),
            1,
            "the background control still receives it"
        );
    }

    #[test]
    fn modal_input_tracks_activation_not_sibling_order_and_revokes_background_capture() {
        use crate::input::Focusability;
        use crate::input::hit::cursor_hit_test_template;
        use crate::layout::taffy::TaffyLayout;
        use crate::tree::attributes::{Keyed, NodeElement, ParentElement};
        use crate::tree::reference::ElementRef;
        use crate::view::{FocusScope, Popup};

        let outside = ElementRef::new();
        let lower = ElementRef::new();
        let upper = ElementRef::new();
        let nested = ElementRef::new();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        let mut engine = TaffyLayout::new(MonospaceMeasure::default());
        let chord = KeyChord::new(Key::Char('k'), Modifiers::NONE);
        let cancelled = Rc::new(RefCell::new(0));
        let bubbled = Rc::new(RefCell::new(0));
        let mut build =
            |tree: &mut Reconciler, show_first, show_second, reverse, background_scope| {
                let count = Rc::clone(&cancelled);
                let click = Rc::clone(&bubbled);
                let first = Popup::new(Point::new(100.0, 40.0))
                    .key("lower")
                    .bind(&lower)
                    .modal(true)
                    .width(80.0)
                    .height(50.0)
                    .sense(Sense::CLICK)
                    .window_shortcut(chord, ShortcutId("lower"))
                    .child(
                        Popup::new(Point::new(220.0, 40.0))
                            .key("child")
                            .bind(&nested)
                            .width(40.0)
                            .height(40.0)
                            .sense(Sense::CLICK)
                            .focusability(Focusability::Sequential)
                            .window_shortcut(chord, ShortcutId("nested")),
                    );
                let second = Popup::new(Point::new(100.0, 40.0))
                    .key("upper")
                    .bind(&upper)
                    .modal(true)
                    .width(80.0)
                    .height(50.0)
                    .sense(Sense::CLICK)
                    .window_shortcut(chord, ShortcutId("upper"));
                let content = div().key("content");
                let content = if reverse {
                    content
                        .child_if(show_second, || second)
                        .child_if(show_first, || first)
                } else {
                    content
                        .child_if(show_first, || first)
                        .child_if(show_second, || second)
                };
                tree.render(
                    div()
                        .window_shortcut(chord, ShortcutId("background"))
                        .on(EventKind::Click, move |_| *click.borrow_mut() += 1)
                        .child(
                            div()
                                .key("outside")
                                .bind(&outside)
                                .width(40.0)
                                .height(30.0)
                                .sense(Sense::DRAG | Sense::CLICK)
                                .focusability(Focusability::Sequential)
                                .on(EventKind::DragCancelled, move |_| *count.borrow_mut() += 1),
                        )
                        .child(content)
                        .child_if(background_scope, || {
                            FocusScope::new()
                                .key("background-scope")
                                .contain_focus(true)
                                .child(div().focusability(Focusability::Sequential))
                        }),
                    &mut cx,
                );
                engine.solve(
                    tree,
                    tree.root().unwrap(),
                    Constraints::loose(Size::new(400.0, 300.0)),
                );
                tree.refresh_popup_anchors();
            };
        let mut router = Router::new();
        build(&mut tree, false, false, false, false);
        let outside_id = tree.resolve(&outside).unwrap();
        router.handle(&tree, &press(Point::new(10.0, 10.0)), 0.0);
        router.handle(
            &tree,
            &Event::PointerMoved {
                pos: Point::new(20.0, 10.0),
            },
            0.0,
        );
        assert!(router.dragging());
        build(&mut tree, true, false, false, false);
        router.settle_focus(&tree, []);
        assert_eq!(
            router.captured(),
            None,
            "modal activation revokes an older background gesture"
        );
        assert_eq!(router.pressed(), None);
        assert_eq!(
            *cancelled.borrow(),
            1,
            "gesture owner receives one cancellation"
        );
        assert_eq!(hit_test_template(&tree, Point::new(10.0, 10.0)), None);
        assert_eq!(
            cursor_hit_test_template(&tree, Point::new(10.0, 10.0)),
            None
        );
        let event = release(Point::new(10.0, 10.0));
        let mut context = EventCtx::new(&event, outside_id, event.pos());
        assert!(
            !handlers::dispatch(&tree, EventKind::Click, &mut context),
            "direct dispatch cannot bypass modal target eligibility"
        );
        let mut context = EventCtx::new(&event, tree.resolve(&nested).unwrap(), event.pos());
        assert!(handlers::dispatch(&tree, EventKind::Click, &mut context));
        assert_eq!(
            *bubbled.borrow(),
            1,
            "eligible popup events still bubble along logical ancestry"
        );
        assert_eq!(
            hit_test_template(&tree, Point::new(230.0, 50.0)),
            Some(tree.resolve(&nested).unwrap()),
            "logical popup descendants remain interactive outside the modal bounds"
        );
        router.focus(&tree, tree.resolve(&nested).unwrap());
        assert_eq!(router.focused(), Some(tree.resolve(&nested).unwrap()));
        assert_eq!(
            router.resolve_shortcut(&tree, Key::Char('k')).unwrap().1,
            ShortcutId("nested")
        );
        build(&mut tree, true, true, false, true);
        router.settle_focus(&tree, []);
        let upper_id = tree.resolve(&upper).unwrap();
        assert_eq!(
            router.focused(),
            Some(upper_id),
            "later modal beats a newly declared background FocusScope"
        );
        assert_eq!(
            hit_test_template(&tree, Point::new(230.0, 50.0)),
            None,
            "unrelated lower popup descendants are blocked"
        );
        assert_eq!(
            hit_test_template(&tree, Point::new(110.0, 50.0)),
            Some(upper_id)
        );
        assert_eq!(
            router.resolve_shortcut(&tree, Key::Char('k')).unwrap().1,
            ShortcutId("upper")
        );
        build(&mut tree, true, true, true, true);
        router.settle_focus(&tree, []);
        assert_eq!(router.focused(), Some(upper_id));
        assert_eq!(
            hit_test_template(&tree, Point::new(110.0, 50.0)),
            Some(upper_id)
        );
        build(&mut tree, true, false, true, false);
        router.settle_focus(&tree, []);
        assert_eq!(
            router.focused(),
            Some(tree.resolve(&nested).unwrap()),
            "closing the top modal resumes its logical descendant focus history"
        );
        build(&mut tree, false, false, false, false);
        router.settle_focus(&tree, []);
        assert_eq!(
            hit_test_template(&tree, Point::new(10.0, 10.0)),
            Some(outside_id)
        );
        assert_eq!(router.focused(), Some(outside_id));
        assert_eq!(
            router.resolve_shortcut(&tree, Key::Char('k')).unwrap().1,
            ShortcutId("background")
        );
    }

    /// The click belongs to the pressed node even when the release point moved
    /// onto its neighbour; the threshold, not the release hit, decides.
    #[test]
    fn a_release_within_the_threshold_clicks_the_pressed_node_across_a_boundary() {
        let (mut reconciler, left, right, log) = laid_out();
        let pressed_at = Point::new(38.0, 20.0);
        let released_at = Point::new(41.0, 20.0);
        assert_eq!(hit_test_template(&reconciler, pressed_at), Some(left));
        assert_eq!(
            hit_test_template(&reconciler, released_at),
            Some(right),
            "the release point is over the other box"
        );

        let mut router = Router::new();
        router.handle(&reconciler, &press(pressed_at), 0.0);
        assert!(router.handle(&reconciler, &release(released_at), 0.1));
        assert_eq!(
            *log.borrow(),
            ["left"],
            "the pressed node is the click target"
        );
        let counts = Rc::new(RefCell::new(Vec::new()));
        for target in [left, right] {
            let counts = Rc::clone(&counts);
            reconciler
                .node_mut(target)
                .unwrap()
                .handlers
                .on_click(move |event| counts.borrow_mut().push(event.clicks));
        }
        router.set_pointer_timing(crate::input::PointerTiming {
            multi_click: std::time::Duration::from_millis(200),
            multi_click_slop: 2.0,
        });
        for (now, horizontal, count) in [
            (1.0, 10.0, 1),
            (1.15, 11.0, 2),
            (1.30, 11.0, 3),
            (1.65, 11.0, 1),
            (1.80, 14.0, 1),
            (2.0, 39.0, 1),
            (2.1, 40.0, 1),
        ] {
            let point = Point::new(horizontal, 20.0);
            router.handle(&reconciler, &press(point), now);
            assert_eq!(router.press_clicks(), count);
            router.handle(&reconciler, &release(point), now + 0.01);
            assert_eq!(counts.borrow().last().copied(), Some(count));
        }
        let point = Point::new(40.0, 20.0);
        router.handle(&reconciler, &press(point), 2.2);
        router.handle(&reconciler, &moved(Point::new(50.0, 20.0)), 2.21);
        router.handle(&reconciler, &moved(point), 2.22);
        let before = counts.borrow().len();
        router.handle(&reconciler, &release(point), 2.23);
        assert_eq!(
            counts.borrow().len(),
            before,
            "returning to the origin must not revive a drag as a click"
        );
        for cancellation in [Event::Focused(false), Event::PointerCancelled] {
            router.handle(&reconciler, &press(point), 3.0);
            router.handle(&reconciler, &release(point), 3.01);
            router.handle(&reconciler, &cancellation, 3.02);
            router.handle(&reconciler, &press(point), 3.03);
            assert_eq!(router.press_clicks(), 1);
            router.handle(&reconciler, &release(Point::new(50.0, 20.0)), 3.04);
            router.handle(&reconciler, &press(point), 3.05);
            assert_eq!(
                router.press_clicks(),
                1,
                "release-only movement must end the sequence"
            );
            router.handle(&reconciler, &Event::PointerCancelled, 3.06);
        }
        router.handle(&reconciler, &press(point), 4.0);
        router.handle(&reconciler, &Event::PointerLeft, 4.01);
        router.handle(&reconciler, &release(point), 4.02);
        for (event, now) in [
            (
                Event::PointerPressed {
                    pos: point,
                    button: PointerButton::Secondary,
                },
                4.03,
            ),
            (
                Event::PointerReleased {
                    pos: point,
                    button: PointerButton::Secondary,
                },
                4.04,
            ),
            (press(point), 4.05),
        ] {
            router.handle(&reconciler, &event, now);
        }
        assert_eq!(
            router.press_clicks(),
            2,
            "another button must not extend or erase the primary sequence"
        );
        router.handle(&reconciler, &release(point), 4.06);
        let mut anim = AnimStore::new();
        let mut context = Cx::new(&mut anim, 0, 400, 300, 4.07, 0.0, 1.0, None);
        reconciler.render_with_stats(crate::tree::element::div(), &mut context);
        router.forget_removed(&reconciler);
        assert!(router.completed.iter().all(Option::is_none));
    }

    /// A release past the threshold was a drag; it must not also click.
    #[test]
    fn a_release_past_the_drag_threshold_is_not_a_click() {
        let (reconciler, _, _, log) = laid_out();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)), 0.0);
        assert!(!router.handle(&reconciler, &release(Point::new(30.0, 20.0)), 0.1));
        assert!(log.borrow().is_empty());
    }

    /// The live press is a routing fact for as long as the button is down, even
    /// when no handler takes the press itself.
    #[test]
    fn a_live_press_is_reported_until_the_button_is_released() {
        let (reconciler, left, _, _) = laid_out();
        let mut router = Router::new();
        assert_eq!(router.pressed(), None);
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)), 0.0);
        assert_eq!(router.pressed(), Some(left));
        router.handle(&reconciler, &release(Point::new(10.0, 10.0)), 0.1);
        assert_eq!(router.pressed(), None);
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
            0.0,
        );
        assert_eq!(router.hovered(), Some(left));
        router.handle(
            &reconciler,
            &Event::PointerMoved {
                pos: Point::new(41.0, 10.0),
            },
            0.1,
        );
        assert_eq!(
            router.hovered(),
            Some(right),
            "moving onto the neighbour moves the hover"
        );
        router.handle(&reconciler, &Event::PointerLeft, 0.2);
        assert_eq!(router.hovered(), None, "the surface no longer holds hover");
    }

    /// Tab walks the focus stops in document order and wraps; a press focuses what it hit
    /// and shows no ring, while keyboard focus does.
    #[test]
    fn tab_walks_the_focus_ring_and_a_press_focuses_what_it_hit() {
        let (mut reconciler, left, right, _) = laid_out();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)), 0.0);
        assert_eq!(router.focused(), Some(left));
        assert!(!router.focus_visible(), "pointer focus shows no ring");

        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.1);
        assert_eq!(router.focused(), Some(right), "Tab moves forward");
        assert!(router.focus_visible(), "keyboard focus shows the ring");
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.2);
        assert_eq!(router.focused(), Some(left), "the ring wraps at the end");

        router.handle(
            &reconciler,
            &Event::Modifiers(Modifiers {
                shift: true,
                ..Modifiers::NONE
            }),
            0.3,
        );
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.4);
        assert_eq!(router.focused(), Some(right), "Shift+Tab walks back");

        router.handle(&reconciler, &press(Point::new(200.0, 200.0)), 0.5);
        assert_eq!(
            router.focused(),
            None,
            "a press on inert ground clears focus"
        );

        {
            let node = reconciler.node_mut(left).unwrap();
            node.element.interaction.focusability = crate::input::Focusability::Programmatic;
            node.element.interaction.sense |= Sense::PASS_THROUGH;
            node.element.paint.shapes.clear();
            node.element.state.clip.mask = crate::foundation::geom::Rect::ZERO;
            node.element.state.layout.border_box = crate::foundation::geom::Rect::ZERO;
        }
        assert!(
            router.focus(&reconciler, left),
            "blank and clipped is not ineligible"
        );
        router.handle(&reconciler, &Event::Modifiers(Modifiers::NONE), 0.6);
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.7);
        assert_eq!(router.focused(), Some(right));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.8);
        assert_eq!(
            router.focused(),
            Some(right),
            "programmatic focus does not join Tab"
        );
        assert!(router.focus(&reconciler, left));
        reconciler.invalidate_layout();
        assert!(!router.forget_removed(&reconciler));
        assert_eq!(
            router.focused(),
            Some(left),
            "measurement invalidation does not remove a layout box"
        );
        reconciler
            .node_mut(left)
            .unwrap()
            .element
            .interaction
            .focusability = crate::input::Focusability::None;
        router.forget_removed(&reconciler);
        assert_eq!(router.focused(), None, "None overrides legacy FOCUSABLE");
        let root = reconciler.root().unwrap();
        for hidden in [false, true] {
            {
                let parent = reconciler.node_mut(root).unwrap();
                parent.element.interaction.disabled = !hidden;
                parent.element.paint.hidden = hidden;
            }
            assert!(
                !router.focus(&reconciler, right),
                "an ancestor blocks focus"
            );
            router.handle(&reconciler, &press(Point::new(60.0, 20.0)), 0.9);
            assert_eq!(router.focused(), None);
        }
        let mut fresh = Reconciler::new();
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        fresh.render(div().focusability(crate::Focusability::Sequential), &mut cx);
        let target = fresh.root().unwrap();
        assert!(
            !router.focus(&fresh, target),
            "an unlaid element has no focus box"
        );
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut fresh,
            target,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        assert!(
            router.focus(&fresh, target),
            "a laid-out zero-area box is eligible"
        );
    }

    #[test]
    fn a_node_shortcut_restores_the_keyboard_ring_after_pointer_focus() {
        let target = crate::ElementRef::new();
        let hits = Rc::new(RefCell::new(0));
        let texts = Rc::new(RefCell::new(0));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        let counted = hits.clone();
        let typed = texts.clone();
        reconciler.render(
            div()
                .bind(&target)
                .width(40.0)
                .height(40.0)
                .sense(Sense::FOCUSABLE)
                .focusability(crate::input::Focusability::Sequential)
                .shortcut(
                    KeyChord::new(Key::Down, Modifiers::NONE),
                    ShortcutId("next"),
                )
                .on(crate::input::handlers::EventKind::Shortcut, move |event| {
                    if event.shortcut == Some(ShortcutId("next")) {
                        *counted.borrow_mut() += 1;
                        event.stop();
                    }
                })
                .on(crate::input::handlers::EventKind::Text, move |event| {
                    *typed.borrow_mut() += 1;
                    event.stop();
                }),
            &mut cx,
        );
        let root = reconciler.root().unwrap();
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let target = reconciler.resolve(&target).unwrap();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)), 0.0);
        assert_eq!(router.focused(), Some(target));
        assert!(!router.focus_visible(), "pointer focus shows no ring");
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Down }, 0.1);
        assert_eq!(*hits.borrow(), 1, "the node shortcut runs");
        assert!(
            router.focus_visible(),
            "keyboard use restores the ring after pointer focus"
        );
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)), 0.2);
        assert!(!router.focus_visible());
        router.handle(&reconciler, &Event::Text("a".into()), 0.3);
        assert_eq!(*texts.borrow(), 1, "typeahead text reaches the control");
        assert!(
            router.focus_visible(),
            "typeahead restores the ring after pointer focus"
        );
    }

    #[test]
    fn arrows_move_focus_by_visual_direction() {
        let (reconciler, left, right, _) = laid_out();
        let mut router = Router::new();
        assert!(router.focus(&reconciler, left));

        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Right }, 0.1));
        assert_eq!(
            router.focused(),
            Some(right),
            "Right moves to the neighbour"
        );
        assert!(router.focus_visible(), "keyboard navigation shows the ring");
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Left }, 0.2));
        assert_eq!(router.focused(), Some(left), "Left moves back");
        assert!(
            !router.handle(&reconciler, &Event::KeyPressed { key: Key::Down }, 0.3),
            "Down has no target and must not jump"
        );
        assert_eq!(router.focused(), Some(left));
    }

    #[test]
    fn spatial_arrows_stay_inside_the_focused_scroll_container() {
        use crate::layout::{Clip, Overflow};
        use crate::{ElementRef, Focusability, Sense};

        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        let mut router = Router::new();
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        let child = ElementRef::new();
        let peer = ElementRef::new();
        reconciler.render(
            div()
                .column()
                .child(
                    div()
                        .column()
                        .width(200.0)
                        .height(60.0)
                        .clip(Clip {
                            x: Overflow::Hidden,
                            y: Overflow::Scroll,
                        })
                        .sense(Sense::SCROLL_OWNED)
                        .child(
                            div()
                                .bind(&child)
                                .width(200.0)
                                .height(40.0)
                                .focusability(Focusability::Sequential),
                        )
                        .child(div().width(200.0).height(160.0)),
                )
                .child(
                    div()
                        .bind(&peer)
                        .width(200.0)
                        .height(40.0)
                        .focusability(Focusability::Sequential),
                ),
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let child_id = reconciler.resolve(&child).unwrap();
        assert!(router.focus(&reconciler, child_id));
        assert!(
            !router.handle(&reconciler, &Event::KeyPressed { key: Key::Down }, 0.1),
            "the scroller claims the arrow instead of moving focus outside"
        );
        assert_eq!(
            router.focused(),
            Some(child_id),
            "focus stays in the scroll container"
        );
    }

    #[test]
    fn tab_at_the_virtual_window_bottom_reveals_the_next_row() {
        use crate::layout::engine::LayoutStore;

        let (mut reconciler, root, focus) = laid_out_virtual();
        let mut router = Router::new();
        assert!(router.focus(&reconciler, focus[4]));
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.1));
        assert_eq!(
            router.focused(),
            Some(focus[4]),
            "the next row is not mounted yet"
        );
        reveal_next_virtual_row(&mut reconciler, root);
        router.settle_focus(&reconciler, []);
        let next = LayoutStore::find_by_id(&reconciler, virtual_focus_id(5))
            .expect("the revealed row is mounted");
        assert_eq!(
            router.focused(),
            Some(next),
            "Tab continues inside the list"
        );
    }

    #[test]
    fn an_arrow_at_the_virtual_window_bottom_reveals_the_next_row() {
        use crate::layout::engine::LayoutStore;

        let (mut reconciler, root, focus) = laid_out_virtual();
        let mut router = Router::new();
        assert!(router.focus(&reconciler, focus[4]));
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Down }, 0.1));
        reveal_next_virtual_row(&mut reconciler, root);
        router.settle_focus(&reconciler, []);
        let next = LayoutStore::find_by_id(&reconciler, virtual_focus_id(5))
            .expect("the revealed row is mounted");
        assert_eq!(
            router.focused(),
            Some(next),
            "Down continues inside the list"
        );
    }

    #[test]
    fn a_composite_collection_is_one_tab_stop_and_tab_leaves_it() {
        let (reconciler, before, after, rows) = laid_out_composite_virtual();
        assert!(rows.len() >= 2, "the viewport realizes more than one row");
        let mut router = Router::new();
        assert!(router.focus(&reconciler, before));
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.1));
        assert_eq!(
            router.focused(),
            Some(rows[0]),
            "Tab enters the collection at its first item"
        );
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Down }, 0.1));
        assert_eq!(
            router.focused(),
            Some(rows[1]),
            "arrows still move between collection items"
        );
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.1));
        assert_eq!(
            router.focused(),
            Some(after),
            "Tab leaves the collection instead of visiting every item"
        );
        assert!(!router.handle(
            &reconciler,
            &Event::Modifiers(Modifiers {
                shift: true,
                ..Modifiers::NONE
            }),
            0.1
        ));
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.1));
        assert_eq!(
            router.focused(),
            Some(rows[1]),
            "Shift+Tab re-enters at the last focused item"
        );
    }

    #[test]
    fn focus_constraints_follow_logical_mounts_not_visual_order() {
        use crate::{
            ElementRef, FocusScope, Focusability, InitialFocus, Keyed, NodeElement, ParentElement,
            RestoreFocus,
        };

        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        let mut router = Router::new();
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        let outside = ElementRef::new();
        let heading = ElementRef::new();
        let first = ElementRef::new();
        let second = ElementRef::new();
        let inner = ElementRef::new();
        let inner_last = ElementRef::new();
        let peer = ElementRef::new();
        let alternate = ElementRef::new();
        #[derive(Default)]
        struct Scene {
            outer: bool,
            looping: bool,
            containing: bool,
            nested: bool,
            peer: bool,
            empty: bool,
            reverse: bool,
            initial: InitialFocus,
            restore: RestoreFocus,
            nested_initial: InitialFocus,
            nested_restore: RestoreFocus,
            alternate: bool,
            trigger: bool,
            peer_initial: InitialFocus,
        }
        let mut scene = Scene {
            outer: true,
            looping: true,
            ..Scene::default()
        };
        let mut build = |reconciler: &mut Reconciler, scene: &Scene| {
            let element = |reference: &ElementRef| {
                div()
                    .bind(reference)
                    .size(SizeClass::fixed(40.0, 40.0))
                    .focusability(Focusability::Sequential)
            };
            let outer = FocusScope::new()
                .key("outer")
                .loop_focus(scene.looping)
                .contain_focus(scene.containing)
                .initial_focus(scene.initial.clone())
                .restore_focus(scene.restore.clone())
                .child(element(&heading).focusability(Focusability::Programmatic))
                .child(element(&first))
                .child(element(&second))
                .child_if(scene.nested, || {
                    FocusScope::new()
                        .key("nested")
                        .contain_focus(true)
                        .initial_focus(scene.nested_initial.clone())
                        .restore_focus(scene.nested_restore.clone())
                        .child(element(&inner))
                        .child(element(&inner_last))
                });
            let sibling = FocusScope::new()
                .key("peer")
                .contain_focus(true)
                .initial_focus(scene.peer_initial.clone())
                .child(element(&peer));
            let content = if scene.reverse {
                div()
                    .row()
                    .child_if(scene.peer, || sibling)
                    .child_if(scene.outer, || outer)
            } else {
                div()
                    .row()
                    .child_if(scene.outer, || outer)
                    .child_if(scene.peer, || sibling)
            }
            .key("focus-content");
            reconciler.render(
                div()
                    .child(element(&outside))
                    .child_if(scene.trigger, || {
                        div()
                            .key("unbound-trigger")
                            .focusability(Focusability::Programmatic)
                    })
                    .child_if(scene.alternate, || element(&alternate).key("alternate"))
                    .child(content)
                    .child_if(scene.empty, || {
                        FocusScope::new().key("empty").contain_focus(true)
                    }),
                &mut cx,
            );
            let root = reconciler.root().unwrap();
            engine.solve(
                reconciler,
                root,
                Constraints::loose(Size::new(400.0, 300.0)),
            );
        };
        build(&mut reconciler, &scene);
        let outside_id = reconciler.resolve(&outside).unwrap();
        let first_id = reconciler.resolve(&first).unwrap();
        let second_id = reconciler.resolve(&second).unwrap();
        let heading_id = reconciler.resolve(&heading).unwrap();
        assert!(router.focus(&reconciler, first_id));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.0);
        assert_eq!(router.focused(), Some(second_id));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.05);
        assert_eq!(
            router.focused(),
            Some(first_id),
            "looping stays in its region"
        );
        assert!(
            router.focus(&reconciler, outside_id),
            "looping permits explicit escape"
        );
        assert!(
            router.focus(&reconciler, heading_id),
            "programmatic-only entry is valid"
        );
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.1);
        assert_eq!(router.focused(), Some(first_id));

        scene.looping = false;
        scene.containing = true;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert!(!router.focus(&reconciler, outside_id));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.2);
        assert_eq!(router.focused(), Some(second_id));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.25);
        assert_eq!(
            router.focused(),
            Some(second_id),
            "containment without loop stops at the edge"
        );
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)), 0.3);
        assert_eq!(
            router.focused(),
            Some(second_id),
            "pointer escape is refused"
        );
        assert!(
            router.focus_visible(),
            "rejected pointer focus does not change keyboard visibility"
        );
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape }, 0.4);
        assert_eq!(
            router.focused(),
            Some(second_id),
            "Escape cannot blur containment"
        );
        router.handle(&reconciler, &Event::Focused(false), 0.5);
        assert_eq!(
            router.focused(),
            Some(second_id),
            "native deactivation does not trigger restoration"
        );

        scene.looping = true;
        scene.nested = true;
        scene.peer = true;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        let peer_id = reconciler.resolve(&peer).unwrap();
        let inner_id = reconciler.resolve(&inner).unwrap();
        let inner_last_id = reconciler.resolve(&inner_last).unwrap();
        assert_eq!(
            router.focused(),
            Some(peer_id),
            "later sibling activates above nested scopes"
        );
        assert!(!router.focus(&reconciler, inner_id));
        scene.reverse = true;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert_eq!(
            router.focused(),
            Some(peer_id),
            "reordering never reactivates a surviving scope"
        );
        scene.reverse = false;
        scene.peer = false;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert_eq!(
            router.focused(),
            Some(inner_id),
            "removal resumes the surviving nested constraint"
        );
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.6);
        assert_eq!(router.focused(), Some(inner_last_id));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.65);
        assert_eq!(
            router.focused(),
            Some(inner_last_id),
            "outer looping does not wrap a nonlooping child constraint"
        );
        assert!(!router.focus(&reconciler, first_id));

        scene.nested = false;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert_eq!(
            router.focused(),
            Some(first_id),
            "invalid last member falls back to the first sequential member"
        );
        assert!(router.focus(&reconciler, second_id));
        scene.containing = false;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert_eq!(
            router.focused(),
            Some(second_id),
            "disabling containment does not blur or restore"
        );
        assert!(router.focus(&reconciler, outside_id));
        scene.containing = true;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert_eq!(
            router.focused(),
            Some(second_id),
            "activation reuses the scope's last eligible member"
        );
        scene.empty = true;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert_eq!(
            router.focused(),
            None,
            "an empty active constraint admits no outside target"
        );
        assert!(!router.focus(&reconciler, outside_id));
        scene.outer = false;
        scene.empty = false;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        assert!(router.focus(&reconciler, outside_id));
        scene.outer = true;
        scene.looping = false;
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        let remounted_first = reconciler.resolve(&first).unwrap();
        assert_ne!(remounted_first, first_id);
        assert_eq!(router.focused(), Some(remounted_first));
        assert!(
            !router.focus(&reconciler, first_id),
            "removed generation never resolves again"
        );

        scene = Scene {
            trigger: true,
            ..Scene::default()
        };
        build(&mut reconciler, &scene);
        router.forget_removed(&reconciler);
        let trigger = reconciler
            .node(reconciler.root().unwrap())
            .unwrap()
            .children[1];
        assert!(router.focus(&reconciler, trigger));
        scene.outer = true;
        scene.nested = true;
        scene.initial = InitialFocus::First;
        scene.restore = RestoreFocus::Previous;
        scene.nested_initial = InitialFocus::Target(inner_last.clone());
        scene.nested_restore = RestoreFocus::Previous;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(reconciler.resolve(&inner_last).unwrap())
        );
        scene.initial = InitialFocus::Target(second.clone());
        scene.nested_initial = InitialFocus::Target(inner.clone());
        scene.restore = RestoreFocus::None;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(reconciler.resolve(&inner_last).unwrap()),
            "policy rebuild cannot replay entry or recapture return"
        );
        scene.outer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(trigger),
            "simultaneous nested removals restore the original without requiring a ref"
        );

        scene.outer = true;
        scene.nested = false;
        scene.initial = InitialFocus::First;
        scene.restore = RestoreFocus::Target(alternate.clone());
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        scene.alternate = true;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        scene.outer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(trigger),
            "unbound return target never binds later"
        );

        scene.outer = true;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        let old_alternate = reconciler.resolve(&alternate).unwrap();
        scene.alternate = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        scene.alternate = true;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_ne!(reconciler.resolve(&alternate).unwrap(), old_alternate);
        scene.outer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(trigger),
            "return reference cannot retarget a remount"
        );

        scene.outer = true;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        scene.outer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(reconciler.resolve(&alternate).unwrap()),
            "a still-live explicit return mount wins over the original"
        );

        scene.outer = true;
        scene.nested = true;
        scene.initial = InitialFocus::First;
        scene.restore = RestoreFocus::Target(heading.clone());
        scene.nested_initial = InitialFocus::First;
        scene.nested_restore = RestoreFocus::Target(heading.clone());
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        scene.nested = false;
        scene.alternate = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(reconciler.resolve(&heading).unwrap()),
            "a nested scope can return to a surviving outer member"
        );
        scene.outer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            None,
            "all invalid return candidates clear focus"
        );

        assert!(router.focus(&reconciler, trigger));
        scene.outer = true;
        scene.nested = true;
        scene.restore = RestoreFocus::Previous;
        scene.nested_restore = RestoreFocus::Previous;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        scene.trigger = false;
        scene.nested = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            None,
            "nested return does not synthesize an outer target"
        );
        scene.outer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);

        scene.outer = true;
        scene.nested = true;
        scene.initial = InitialFocus::Target(second.clone());
        scene.nested_initial = InitialFocus::Target(inner_last.clone());
        scene.peer = true;
        scene.peer_initial = InitialFocus::First;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(router.focused(), Some(reconciler.resolve(&peer).unwrap()));
        scene.peer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(reconciler.resolve(&inner).unwrap()),
            "suspended sibling entry was consumed, not deferred"
        );
        scene.outer = false;
        scene.nested = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);

        scene.outer = true;
        scene.restore = RestoreFocus::Previous;
        build(&mut reconciler, &scene);
        let second = reconciler.resolve(&second).unwrap();
        router.settle_focus(&reconciler, [second, first_id]);
        assert_eq!(
            router.focused(),
            Some(second),
            "invalid last request preserves the last valid explicit request"
        );
        assert!(router.focus(&reconciler, reconciler.resolve(&outside).unwrap()));
        scene.outer = false;
        build(&mut reconciler, &scene);
        router.settle_focus(&reconciler, []);
        assert_eq!(
            router.focused(),
            Some(reconciler.resolve(&outside).unwrap()),
            "deliberate outside focus cancels restoration"
        );

        let (other, other_left, _, _) = laid_out();
        assert!(
            router.focus(&other, other_left),
            "another runtime cannot reuse the old constraint stack"
        );
        assert_eq!(router.focused(), Some(other_left));
    }

    #[test]
    fn enter_opens_an_explicit_scope_and_escape_restores_its_invoker() {
        use crate::input::handlers::EventKind;
        use crate::{ElementRef, FocusScope, Focusability, Keyed, NodeElement, ParentElement};

        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        let mut router = Router::new();
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        let invoker = ElementRef::new();
        let inner_first = ElementRef::new();
        let inner_last = ElementRef::new();
        let peer = ElementRef::new();
        let open = ShortcutId("test.open-inner");
        let entry = inner_first.clone();
        reconciler.render(
            div()
                .column()
                .child(
                    div()
                        .bind(&invoker)
                        .size(SizeClass::fixed(40.0, 40.0))
                        .focusability(Focusability::Sequential)
                        .shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), open)
                        .on(EventKind::Shortcut, move |ctx| {
                            if ctx.shortcut == Some(open) {
                                ctx.focus(&entry);
                            }
                        }),
                )
                .child(
                    FocusScope::new()
                        .key("inner")
                        .explicit_entry(true)
                        .child(
                            div()
                                .bind(&inner_first)
                                .size(SizeClass::fixed(40.0, 40.0))
                                .focusability(Focusability::Programmatic),
                        )
                        .child(
                            div()
                                .bind(&inner_last)
                                .size(SizeClass::fixed(40.0, 40.0))
                                .focusability(Focusability::Programmatic),
                        ),
                )
                .child(
                    div()
                        .bind(&peer)
                        .size(SizeClass::fixed(40.0, 40.0))
                        .focusability(Focusability::Sequential),
                ),
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let invoker_id = reconciler.resolve(&invoker).unwrap();
        let inner_first_id = reconciler.resolve(&inner_first).unwrap();
        let peer_id = reconciler.resolve(&peer).unwrap();

        assert!(router.focus(&reconciler, invoker_id));
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Enter }, 0.1));
        router.settle_focus(&reconciler, reconciler.take_focus_requests());
        assert_eq!(
            router.focused(),
            Some(inner_first_id),
            "Enter moves into the dormant inner scope"
        );
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape }, 0.2));
        assert_eq!(
            router.focused(),
            Some(invoker_id),
            "Escape leaves one level and restores the invoker"
        );
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.3));
        assert_eq!(
            router.focused(),
            Some(peer_id),
            "a dormant scope is not an implicit tab stop"
        );
    }

    /// A drag source carrying text, a target taking text, and a log of the transitions.
    struct DragScene {
        log: Rc<RefCell<Vec<String>>>,
        accepted: Vec<String>,
        native: bool,
    }

    test_declaration!(DragScene);
    impl DragScene {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().row().declare(cx, tree);
            let mut source = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::foundation::geom::Color::from_rgba8(40, 40, 40, 255))
                .drag_data(DragData::bytes("text/plain", "carried"));
            if self.native {
                source = source.drag_out();
            }
            let source = source.build(cx, tree);
            let target = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::foundation::geom::Color::from_rgba8(80, 80, 80, 255))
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
            tree.on(target, EventKind::Drop, move |ctx| {
                if let Some(crate::input::handlers::DropPhase::Dropped(report)) = &ctx.drop {
                    log.borrow_mut()
                        .push(format!("took {}", report.data.text().unwrap_or_default()));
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

    fn laid_out_drag_with(
        accepted: &[&str],
        native: bool,
    ) -> (Reconciler, NodeId, NodeId, Rc<RefCell<Vec<String>>>) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            DragScene {
                log: Rc::clone(&log),
                accepted: accepted.iter().map(|s| (*s).to_owned()).collect(),
                native,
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

    fn laid_out_drag(accepted: &[&str]) -> (Reconciler, NodeId, NodeId, Rc<RefCell<Vec<String>>>) {
        laid_out_drag_with(accepted, false)
    }

    fn moved(pos: Point) -> Event {
        Event::PointerMoved { pos }
    }

    struct DropScene {
        log: Rc<RefCell<Vec<String>>>,
    }

    test_declaration!(DropScene);
    impl DropScene {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().size(SizeClass::fixed(200.0, 200.0)).declare(cx, tree);
            let target = div()
                .size(SizeClass::fixed(100.0, 100.0))
                .accept_drop(["text/*"])
                .build(cx, tree);
            tree.child(root, target);
            let log = Rc::clone(&self.log);
            tree.on(
                target,
                EventKind::DropEntered | EventKind::DropLeft | EventKind::Drop,
                move |ctx| match &ctx.drop {
                    Some(crate::input::handlers::DropPhase::Entered { types, .. }) => {
                        log.borrow_mut().push(format!("enter {}", types.join(",")));
                    }
                    Some(crate::input::handlers::DropPhase::Left) => {
                        log.borrow_mut().push(String::from("left"));
                    }
                    Some(crate::input::handlers::DropPhase::Dropped(report)) => {
                        log.borrow_mut()
                            .push(format!("drop {}", report.data.text().unwrap_or_default()));
                    }
                    None => {}
                },
            );
            root
        }
    }

    fn laid_out_drop() -> (Reconciler, NodeId, Rc<RefCell<Vec<String>>>) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            DropScene {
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
        let target = reconciler.node(root).expect("root").children[0];
        (reconciler, target, log)
    }

    #[test]
    fn a_foreign_drag_enters_and_drops_its_payload_on_an_accepting_target() {
        use crate::input::dnd::{DndEvent, DragData, DropEffects, Performer};
        let (reconciler, _target, log) = laid_out_drop();
        let mut router = Router::new();
        assert!(router.handle(
            &reconciler,
            &Event::Dnd(DndEvent::Entered {
                pos: Point::new(20.0, 20.0),
                types: vec![String::from("text/plain")],
                effects: DropEffects::COPY,
            }),
            0.0
        ));
        assert!(router.handle(
            &reconciler,
            &Event::Dnd(DndEvent::Dropped {
                pos: Point::new(20.0, 20.0),
                data: DragData::bytes("text/plain", "hello"),
                button: PointerButton::Primary,
                performer: Performer::Target,
            }),
            0.1
        ));
        assert_eq!(&*log.borrow(), &["enter text/plain", "drop hello"]);
    }

    #[test]
    fn a_foreign_drag_leaves_without_dropping_and_an_unaccepted_type_finds_no_target() {
        use crate::input::dnd::{DndEvent, DropEffects};
        let (reconciler, _, log) = laid_out_drop();
        let mut router = Router::new();
        router.handle(
            &reconciler,
            &Event::Dnd(DndEvent::Entered {
                pos: Point::new(20.0, 20.0),
                types: vec![String::from("image/png")],
                effects: DropEffects::COPY,
            }),
            0.0,
        );
        assert!(
            log.borrow().is_empty(),
            "a target that does not take image/png never hears the enter"
        );
        router.handle(
            &reconciler,
            &Event::Dnd(DndEvent::Entered {
                pos: Point::new(20.0, 20.0),
                types: vec![String::from("text/plain")],
                effects: DropEffects::COPY,
            }),
            0.1,
        );
        router.handle(&reconciler, &Event::Dnd(DndEvent::Left), 0.2);
        assert_eq!(&*log.borrow(), &["enter text/plain", "left"]);
    }

    /// The drag owner keeps the pointer past its own box; a release there drops on the
    /// target that takes the payload, and the gesture never also clicks.
    #[test]
    fn a_drag_captures_the_pointer_and_drops_on_a_target_that_takes_the_payload() {
        let (mut reconciler, source, target, log) = laid_out_drag(&["text/plain"]);
        let samples_seen = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&samples_seen);
        reconciler
            .node_mut(source)
            .unwrap()
            .handlers
            .on(EventKind::DragMoved, move |event| {
                recorded.borrow_mut().extend(event.coalesced_events())
            });
        let target_route = reconciler.node(target).expect("target").route;
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)), 0.0);
        assert_eq!(router.captured(), Some(source));
        assert!(!router.dragging(), "a press has not travelled yet");
        assert!(!router.pointer_move_boundary(&reconciler, Point::new(21.0, 20.0)));
        assert!(router.pointer_move_boundary(&reconciler, Point::new(30.0, 20.0)));

        router.handle(&reconciler, &moved(Point::new(30.0, 20.0)), 0.1);
        assert!(router.dragging(), "the move crossed the threshold");
        assert!(!router.pointer_move_boundary(&reconciler, Point::new(20.0, 20.0)));
        assert!(router.pointer_move_boundary(&reconciler, Point::new(60.0, 20.0)));
        let samples = [Point::new(40.0, 20.0), Point::new(60.0, 20.0)];
        router.handle_with_samples(&reconciler, &moved(Point::new(60.0, 20.0)), 0.2, &samples);
        assert_eq!(*samples_seen.borrow(), samples.map(moved));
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

        router.handle(&reconciler, &release(Point::new(60.0, 20.0)), 0.3);
        assert_eq!(router.captured(), None, "the release ends the capture");
        let dropped = format!("dropped Some({target_route:?})");
        assert_eq!(
            log.borrow().last().map(String::as_str),
            Some(dropped.as_str()),
            "the drop names the target by its declaration path"
        );
        assert!(
            log.borrow().iter().any(|entry| entry == "took carried"),
            "the accepting target receives the carried payload: {:?}",
            log.borrow()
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
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)), 0.0);
        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)), 0.1);
        assert_eq!(
            router.drag_target(),
            None,
            "the target takes only image/png"
        );
        router.handle(&reconciler, &release(Point::new(60.0, 20.0)), 0.2);
        assert_eq!(
            log.borrow().last().map(String::as_str),
            Some("dropped None"),
            "the release over an unwilling target lands on nothing"
        );
    }

    /// A `drag_out` source hands the gesture to the host instead of starting an in-app
    /// drop. The platform's finished event is the only outcome the source hears.
    #[test]
    fn a_native_drag_leaves_as_a_host_request_and_settles_the_source() {
        use crate::input::dnd::{DndEvent, DropEffect, DropOutcome, Performer};
        let (reconciler, _, _, log) = laid_out_drag_with(&["text/plain"], true);
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)), 0.0);
        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)), 0.1);

        let (data, bounds, origin) = router
            .take_native_drag()
            .expect("the host is asked to run the drag");
        assert_eq!(data.text(), Some("carried"));
        let bounds = bounds.expect("the source box travels with the request");
        assert!((bounds.size.w - 40.0).abs() < 0.5);
        assert!((bounds.size.h - 40.0).abs() < 0.5);
        assert_eq!(origin, Point::new(20.0, 20.0));
        assert_eq!(router.captured(), None, "the host owns the gesture now");
        assert!(
            router.take_native_drag().is_none(),
            "the request is taken once"
        );

        router.handle(&reconciler, &release(Point::new(60.0, 20.0)), 0.2);
        assert!(
            !log.borrow().iter().any(|entry| entry == "clicked"),
            "an operating-system drag never becomes a click"
        );
        router.handle(
            &reconciler,
            &Event::Dnd(DndEvent::Finished {
                outcome: Some(DropOutcome {
                    action: DropEffect::Copy,
                    performed_by: Performer::Target,
                }),
            }),
            0.3,
        );
        assert_eq!(
            log.borrow().last().map(String::as_str),
            Some("dropped None"),
            "the source learns the gesture left without an in-app target"
        );
    }

    /// Escape ends the drag without a drop; the later release neither clicks nor drops.
    #[test]
    fn escape_cancels_a_drag_and_the_release_falls_through() {
        let (reconciler, _, _, log) = laid_out_drag(&["text/plain"]);
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(20.0, 20.0)), 0.0);
        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)), 0.1);
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape }, 0.2));
        assert_eq!(router.command_result(), CommandResult::Handled);
        assert_eq!(router.captured(), None);
        assert!(!router.handle(&reconciler, &release(Point::new(60.0, 20.0)), 0.3));
        assert_eq!(
            log.borrow().last().map(String::as_str),
            Some("cancelled"),
            "the cancel is the last thing the source heard"
        );
        for cancellation in [Event::PointerCancelled, Event::Focused(false)] {
            log.borrow_mut().clear();
            router.handle(&reconciler, &press(Point::new(20.0, 20.0)), 0.0);
            router.handle(&reconciler, &moved(Point::new(60.0, 20.0)), 0.1);
            assert!(router.handle(&reconciler, &cancellation, 0.2));
            assert_eq!(router.captured(), None);
            assert_eq!(router.pressed(), None);
            assert_eq!(router.drag_target(), None);
            assert!(!router.handle(&reconciler, &cancellation, 0.3));
            assert!(!router.handle(&reconciler, &release(Point::new(60.0, 20.0)), 0.4));
            assert_eq!(log.borrow().as_slice(), ["started", "cancelled"]);
        }
    }

    const CTRL: Modifiers = Modifiers {
        shift: false,
        ctrl: true,
        alt: false,
        logo: false,
    };

    /// One window shortcut that a test can make inert.
    struct DisabledShortcut {
        log: Rc<RefCell<Vec<&'static str>>>,
        disabled: bool,
    }

    test_declaration!(DisabledShortcut);
    impl DisabledShortcut {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().build(cx, tree);
            let button = div()
                .window_shortcut(
                    KeyChord::new(Key::Char('k'), Modifiers::NONE),
                    ShortcutId("blocked"),
                )
                .disabled(self.disabled)
                .build(cx, tree);
            tree.child(root, button);
            let log = Rc::clone(&self.log);
            tree.on_shortcut(button, move |ctx| {
                if let Some(id) = ctx.shortcut {
                    log.borrow_mut().push(id.0);
                }
            });
            root
        }
    }

    #[test]
    fn a_disabled_node_does_not_resolve_its_shortcut() {
        for disabled in [true, false] {
            let log = Rc::new(RefCell::new(Vec::new()));
            let mut anim = AnimStore::new();
            let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
            let mut reconciler = Reconciler::new();
            reconciler.render_with_stats(
                DisabledShortcut {
                    log: Rc::clone(&log),
                    disabled,
                },
                &mut cx,
            );
            let mut router = Router::new();
            let handled = router.handle(
                &reconciler,
                &Event::KeyPressed {
                    key: Key::Char('k'),
                },
                0.0,
            );
            assert_eq!(
                handled, !disabled,
                "only an enabled node resolves and fires its binding"
            );
            assert_eq!(
                *log.borrow(),
                if disabled { vec![] } else { vec!["blocked"] }
            );
        }
    }

    #[test]
    fn a_disabled_parent_removes_its_subtree_from_hit_testing() {
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            div()
                .size(SizeClass::fixed(100.0, 100.0))
                .disabled(true)
                .child(div().size(SizeClass::fixed(50.0, 50.0)).sense(Sense::CLICK)),
            &mut cx,
        );
        let root = reconciler.root().expect("root");
        let child = reconciler.node(root).expect("root").children[0];
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        assert!(
            reconciler.node(child).expect("child").is_disabled(),
            "the style pass folds an ancestor's disabled flag into the child"
        );
        assert_eq!(
            hit_test_template(&reconciler, Point::new(25.0, 25.0)),
            None,
            "a child cannot re-enable itself under a disabled ancestor"
        );
    }

    /// A window binding on the left box and a node binding on the right, both on Ctrl+K.
    struct Scoped {
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    test_declaration!(Scoped);
    impl Scoped {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().row().declare(cx, tree);
            let chord = KeyChord::new(Key::Char('k'), CTRL);
            let left = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .background_color(crate::foundation::geom::Color::from_rgba8(40, 40, 40, 255))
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
                .background_color(crate::foundation::geom::Color::from_rgba8(80, 80, 80, 255))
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

    fn laid_out_scoped() -> (Reconciler, NodeId, NodeId, Rc<RefCell<Vec<&'static str>>>) {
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

    /// Pointer movement cannot change the target of a keyboard command.
    #[test]
    fn a_node_binding_needs_focus_and_hover_cannot_take_a_window_command() {
        let (reconciler, left, right, log) = laid_out_scoped();
        let mut router = Router::new();
        router.handle(&reconciler, &Event::Modifiers(CTRL), 0.0);
        router.handle(&reconciler, &ctrl_k(), 0.1);
        assert_eq!(
            *log.borrow(),
            ["window"],
            "no focus, so only the window tier"
        );

        router.handle(&reconciler, &moved(Point::new(60.0, 20.0)), 0.2);
        assert_eq!(router.hovered(), Some(right));
        router.handle(&reconciler, &ctrl_k(), 0.3);
        assert_eq!(
            *log.borrow(),
            ["window", "window"],
            "hover alone does not activate a keyboard binding"
        );

        router.focus(&reconciler, left);
        router.handle(&reconciler, &ctrl_k(), 0.35);
        assert_eq!(
            *log.borrow(),
            ["window", "window", "window"],
            "hover cannot take the key from another focused control"
        );
        router.handle(&reconciler, &Event::PointerLeft, 0.4);
        router.handle(&reconciler, &press(Point::new(60.0, 20.0)), 0.5);
        router.handle(&reconciler, &ctrl_k(), 0.6);
        assert_eq!(
            *log.borrow(),
            ["window", "window", "window", "node"],
            "focus alone also puts it in reach"
        );
    }

    #[test]
    fn command_continuation_and_disabled_ownership_control_the_focus_fallback() {
        use crate::tree::attributes::Interactive;
        use std::cell::Cell;

        let decision = Rc::new(Cell::new(CommandResult::Continue));
        let log = Rc::new(RefCell::new(Vec::new()));
        let chord = KeyChord::new(Key::Char('k'), CTRL);
        let child_decision = Rc::clone(&decision);
        let parent_log = Rc::clone(&log);
        let window_log = Rc::clone(&log);
        let mut anim = AnimStore::new();
        let mut context = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut tree = Reconciler::new();
        tree.render(
            div()
                .window_shortcut(chord, ShortcutId("window"))
                .on(EventKind::Shortcut, move |_| {
                    window_log.borrow_mut().push("window")
                })
                .child(
                    div()
                        .shortcut(chord, ShortcutId("parent"))
                        .on(EventKind::Shortcut, move |_| {
                            parent_log.borrow_mut().push("parent")
                        })
                        .child(
                            div()
                                .size(SizeClass::fixed(40.0, 40.0))
                                .sense(Sense::FOCUSABLE)
                                .shortcut(
                                    chord.allowing(Modifiers {
                                        shift: true,
                                        ..Modifiers::NONE
                                    }),
                                    ShortcutId("child"),
                                )
                                .on(EventKind::Shortcut, move |event| {
                                    event.set_command_result(child_decision.get());
                                }),
                        ),
                ),
            &mut context,
        );
        let root = tree.root().unwrap();
        let parent = tree.node(root).unwrap().children[0];
        let child = tree.node(parent).unwrap().children[0];
        let mut layout = BuiltinLayout::new(MonospaceMeasure::default());
        layout.solve(&mut tree, root, Constraints::loose(Size::new(400.0, 300.0)));
        let mut router = Router::new();
        router.focus(&tree, child);
        assert_eq!(router.focused(), Some(child));
        router.handle(&tree, &Event::Modifiers(CTRL), 0.0);
        router.handle(&tree, &ctrl_k(), 0.1);
        assert_eq!(*log.borrow(), ["parent"]);
        assert_eq!(router.take_shortcut(), Some((parent, ShortcutId("parent"))));

        decision.set(CommandResult::Disabled);
        router.handle(&tree, &ctrl_k(), 0.2);
        assert_eq!(router.command_result(), CommandResult::Disabled);
        assert_eq!(router.take_shortcut(), None);
        assert_eq!(
            *log.borrow(),
            ["parent"],
            "disabled commands cannot fall through"
        );

        decision.set(CommandResult::Handled);
        router.handle(&tree, &ctrl_k(), 0.3);
        assert_eq!(router.take_shortcut(), Some((child, ShortcutId("child"))));
        assert_eq!(
            *log.borrow(),
            ["parent"],
            "focus ownership precedes chord specificity"
        );
    }

    /// Tab is focus navigation only: no node, window or application binding may run.
    #[test]
    fn tab_only_moves_focus_and_ignores_bindings() {
        use crate::tree::attributes::ParentElement;

        let (reconciler, left, right, log) = laid_out_scoped();
        let mut router = Router::new();
        router.focus(&reconciler, right);
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.0));
        assert_eq!(router.focused(), Some(left), "Tab wraps to the other stop");
        assert!(
            log.borrow().is_empty(),
            "the window Tab binding did not run"
        );
        assert_eq!(router.command_result(), CommandResult::Handled);

        let (reconciler, left, right, _) = laid_out();
        let mut router = Router::new();
        router.focus(&reconciler, left);
        router.handle(&reconciler, &Event::Modifiers(CTRL), 0.1);
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.2);
        assert_eq!(
            router.focused(),
            Some(left),
            "modified Tab has no implicit action"
        );
        router.handle(&reconciler, &Event::Modifiers(Modifiers::NONE), 0.3);
        assert!(router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.4));
        assert_eq!(router.focused(), Some(right));
        router.handle(
            &reconciler,
            &Event::Modifiers(Modifiers {
                shift: true,
                ..Modifiers::NONE
            }),
            0.5,
        );
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.6);
        assert_eq!(router.focused(), Some(left));

        let fired = Rc::new(RefCell::new(0));
        let binding_fired = Rc::clone(&fired);
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render(
            div()
                .row()
                .child(
                    div()
                        .sense(Sense::FOCUSABLE)
                        .width(40.0)
                        .height(40.0)
                        .shortcut(
                            KeyChord::new(Key::Tab, Modifiers::NONE),
                            ShortcutId("ignored-tab"),
                        )
                        .on(EventKind::Shortcut, move |_| {
                            *binding_fired.borrow_mut() += 1
                        }),
                )
                .child(div().sense(Sense::FOCUSABLE).width(40.0).height(40.0)),
            &mut cx,
        );
        let root = reconciler.root().unwrap();
        let mut layout = BuiltinLayout::new(MonospaceMeasure::default());
        layout.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        let children = &reconciler.node(root).unwrap().children;
        let (left, right) = (children[0], children[1]);
        let mut router = Router::new();
        router.focus(&reconciler, left);
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Tab }, 0.7);
        assert_eq!(router.focused(), Some(right));
        assert_eq!(*fired.borrow(), 0, "the node Tab binding did not run");
        assert_eq!(router.take_shortcut(), None);
    }

    /// An unclaimed cancellation key does not invalidate the text focus.
    #[test]
    fn escape_runs_a_binding_or_preserves_ordinary_focus() {
        let (reconciler, _, right, log) = laid_out_scoped();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(60.0, 20.0)), 0.0);
        router.handle(&reconciler, &release(Point::new(60.0, 20.0)), 0.01);
        assert_eq!(router.focused(), Some(right));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape }, 0.1);
        assert_eq!(*log.borrow(), ["escape"], "the Escape binding fired");
        assert_eq!(router.focused(), Some(right), "a bound Escape keeps focus");

        let (reconciler, left, _, _) = laid_out();
        let mut router = Router::new();
        router.handle(&reconciler, &press(Point::new(10.0, 10.0)), 0.2);
        router.handle(&reconciler, &release(Point::new(10.0, 10.0)), 0.21);
        assert_eq!(router.focused(), Some(left));
        router.handle(&reconciler, &Event::KeyPressed { key: Key::Escape }, 0.3);
        assert_eq!(
            router.focused(),
            Some(left),
            "an unbound Escape keeps focus"
        );
        assert_eq!(router.command_result(), CommandResult::Continue);
    }

    /// A chord that names its modifiers beats one of the same keys that leaves one free,
    /// on the same node and whatever the declaration order.
    #[test]
    fn a_more_specific_chord_wins_the_tie() {
        let log = Rc::new(RefCell::new(Vec::new()));
        struct Chords {
            log: Rc<RefCell<Vec<&'static str>>>,
        }
        test_declaration!(Chords);
        impl Chords {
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
        router.handle(&reconciler, &Event::Modifiers(CTRL), 0.0);
        router.handle(&reconciler, &ctrl_k(), 0.1);
        router.handle(
            &reconciler,
            &Event::Modifiers(Modifiers {
                shift: true,
                ..CTRL
            }),
            0.2,
        );
        router.handle(&reconciler, &ctrl_k(), 0.3);
        assert_eq!(
            *log.borrow(),
            ["exact", "free"],
            "the exact chord wins where both match, and Shift reaches the free one alone"
        );
    }

    /// Conflicting window commands have no focus route to distinguish them.
    #[test]
    fn ambiguous_window_bindings_do_not_choose_by_depth_or_paint_order() {
        let log = Rc::new(RefCell::new(Vec::new()));
        struct Nested {
            log: Rc<RefCell<Vec<&'static str>>>,
        }
        test_declaration!(Nested);
        impl Nested {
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
        router.handle(&reconciler, &Event::Modifiers(CTRL), 0.0);
        router.handle(&reconciler, &ctrl_k(), 0.1);
        assert!(log.borrow().is_empty());
        assert_eq!(router.pending_shortcut(), None);
    }

    /// A row that hears the secondary button, next to one that does not.
    struct SecondaryRow {
        log: Rc<RefCell<Vec<u32>>>,
    }

    test_declaration!(SecondaryRow);

    impl SecondaryRow {
        fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
            let root = div().row().declare(cx, tree);
            let hears = div()
                .size(SizeClass::fixed(40.0, 40.0))
                .sense(Sense::SECONDARY)
                .build(cx, tree);
            let inert = div().size(SizeClass::fixed(40.0, 40.0)).build(cx, tree);
            tree.child(root, hears);
            tree.child(root, inert);
            let log = Rc::clone(&self.log);
            tree.on(hears, EventKind::SecondaryClick, move |event| {
                log.borrow_mut().push(event.clicks);
            });
            root
        }
    }

    fn secondary_laid_out() -> (Reconciler, Rc<RefCell<Vec<u32>>>) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            SecondaryRow {
                log: Rc::clone(&log),
            },
            &mut cx,
        );
        let root = reconciler.root().expect("the row declares a root");
        let mut engine = BuiltinLayout::new(MonospaceMeasure::default());
        engine.solve(
            &mut reconciler,
            root,
            Constraints::loose(Size::new(400.0, 300.0)),
        );
        (reconciler, log)
    }

    #[test]
    fn a_secondary_tap_clicks_only_the_node_that_declared_the_button() {
        let (reconciler, log) = secondary_laid_out();
        let mut router = Router::new();
        let pressed = |x: f32, y: f32| Event::PointerPressed {
            pos: Point::new(x, y),
            button: PointerButton::Secondary,
        };
        let released = |x: f32, y: f32| Event::PointerReleased {
            pos: Point::new(x, y),
            button: PointerButton::Secondary,
        };

        router.handle(&reconciler, &pressed(10.0, 10.0), 0.0);
        router.handle(&reconciler, &released(10.0, 10.0), 0.1);
        assert_eq!(*log.borrow(), [1], "a short secondary tap clicks once");

        router.handle(&reconciler, &pressed(10.0, 10.0), 1.0);
        router.handle(
            &reconciler,
            &Event::PointerMoved {
                pos: Point::new(80.0, 80.0),
            },
            1.1,
        );
        router.handle(&reconciler, &released(80.0, 80.0), 1.2);
        assert_eq!(*log.borrow(), [1], "a drag is not a secondary click");

        router.handle(&reconciler, &pressed(50.0, 10.0), 2.0);
        router.handle(&reconciler, &released(50.0, 10.0), 2.1);
        assert_eq!(
            *log.borrow(),
            [1],
            "a row that never declared the button hears nothing"
        );
    }

    #[test]
    fn a_middle_tap_clicks_the_node_that_declared_the_button() {
        struct MiddleRow {
            log: Rc<RefCell<Vec<u32>>>,
        }
        test_declaration!(MiddleRow);
        impl MiddleRow {
            fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
                let root = div().row().declare(cx, tree);
                let hears = div()
                    .size(SizeClass::fixed(40.0, 40.0))
                    .sense(Sense::MIDDLE)
                    .build(cx, tree);
                tree.child(root, hears);
                let log = Rc::clone(&self.log);
                tree.on(hears, EventKind::MiddleClick, move |event| {
                    log.borrow_mut().push(event.clicks);
                });
                root
            }
        }

        let log = Rc::new(RefCell::new(Vec::new()));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 400, 300, 0.0, 0.0, 1.0, None);
        let mut reconciler = Reconciler::new();
        reconciler.render_with_stats(
            MiddleRow {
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
        router.handle(
            &reconciler,
            &Event::PointerPressed {
                pos: Point::new(10.0, 10.0),
                button: PointerButton::Middle,
            },
            0.0,
        );
        router.handle(
            &reconciler,
            &Event::PointerReleased {
                pos: Point::new(10.0, 10.0),
                button: PointerButton::Middle,
            },
            0.1,
        );
        assert_eq!(*log.borrow(), [1]);
    }
}
