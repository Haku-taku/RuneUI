//! Element-attached visual feedback for accepted interactions.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::reactive::anim::MotionPreference;
use crate::render::draw::DrawList;
use crate::{Corners, NodeId, Point, Rect, Size};

/// Geometry and motion policy for one visual-feedback sample.
#[derive(Clone, Copy, Debug)]
pub struct IndicationFrame {
    pub now: f64,
    pub size: Size,
    pub motion: MotionPreference,
}

/// Paint feedback inside the owner's transformed and rounded border box.
///
/// Coordinates follow the draw list's current element transform, as for Content.
/// The feedback clip does not clip the owner's content, children, or focus ring.
pub struct IndicationPaintCtx<'frame> {
    pub list: &'frame mut DrawList,
    pub owner: NodeId,
    pub rect: Rect,
    pub corners: Corners,
}

/// Identity of one accepted press, distinct from subsequent presses on the same node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PressId(u64);

/// Ordered input facts delivered to an element's visual feedback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InteractionEvent {
    /// A primary press accepted by the router, in the owner's border-box coordinates.
    PressStarted { press: PressId, origin: Point },
    /// The matching button was released, whether or not it produced a click.
    PressReleased { press: PressId },
    /// Capture, eligibility, or the mounted attachment was lost.
    PressCancelled { press: PressId },
}

/// Immutable visual policy with mutable state private to each mounted element.
///
/// Interactions do not consume input or invoke business actions. Re-declaring the
/// same implementation updates its description without recreating its state.
pub trait Indication: PartialEq + 'static {
    type State: 'static;

    fn create_state(&self) -> Self::State;

    fn update_state(&self, _previous: &Self, _state: &mut Self::State) {}

    /// Observe an accepted fact at the injected monotonic time in seconds.
    fn interact(&self, state: &mut Self::State, interaction: InteractionEvent, now: f64);

    /// Sample feedback; return true only while another sample can change it.
    fn advance(&self, _state: &mut Self::State, _frame: IndicationFrame) -> bool {
        false
    }

    /// Emit feedback below the owner's content and children, without changing layout.
    fn paint(&self, _state: &Self::State, _cx: &mut IndicationPaintCtx<'_>) {}
}

trait Description {
    fn same(&self, other: &dyn Description) -> bool;
    fn as_any(&self) -> &dyn Any;
    fn install(self: Rc<Self>, current: &mut Option<Box<dyn RuntimeIndication>>, now: f64);
}

impl<Policy: Indication> Description for Policy {
    fn same(&self, other: &dyn Description) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self == other)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn install(self: Rc<Self>, current: &mut Option<Box<dyn RuntimeIndication>>, now: f64) {
        if let Some(mounted) = current
            .as_mut()
            .and_then(|mounted| mounted.as_any_mut().downcast_mut::<Mounted<Policy>>())
        {
            if mounted.description != self {
                self.update_state(&mounted.description, &mut mounted.state);
                mounted.description = self.clone();
            }
            return;
        }
        if let Some(previous) = current {
            previous.cancel(now);
        }
        *current = Some(Box::new(Mounted {
            description: self.clone(),
            state: self.create_state(),
            press: None,
        }));
    }
}

#[derive(Clone)]
pub(crate) struct IndicationValue(Rc<dyn Description>);

impl IndicationValue {
    pub(crate) fn new(policy: impl Indication) -> Self {
        Self(Rc::new(policy))
    }
}

impl PartialEq for IndicationValue {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0.same(other.0.as_ref())
    }
}

impl fmt::Debug for IndicationValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IndicationValue")
            .finish_non_exhaustive()
    }
}

trait RuntimeIndication {
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn interact(&mut self, interaction: InteractionEvent, now: f64);
    fn cancel(&mut self, now: f64);
    fn advance(&mut self, frame: IndicationFrame) -> bool;
    fn paint(&self, cx: &mut IndicationPaintCtx<'_>);
}

struct Mounted<Policy: Indication> {
    description: Rc<Policy>,
    state: Policy::State,
    press: Option<PressId>,
}

impl<Policy: Indication> RuntimeIndication for Mounted<Policy> {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn interact(&mut self, interaction: InteractionEvent, now: f64) {
        match interaction {
            InteractionEvent::PressStarted { press, .. } => {
                self.cancel(now);
                self.press = Some(press);
            }
            InteractionEvent::PressReleased { press }
            | InteractionEvent::PressCancelled { press } => {
                if self.press != Some(press) {
                    return;
                }
                self.press = None;
            }
        }
        self.description.interact(&mut self.state, interaction, now);
    }

    fn cancel(&mut self, now: f64) {
        if let Some(press) = self.press.take() {
            self.description.interact(
                &mut self.state,
                InteractionEvent::PressCancelled { press },
                now,
            );
        }
    }

    fn advance(&mut self, frame: IndicationFrame) -> bool {
        self.description.advance(&mut self.state, frame)
    }

    fn paint(&self, cx: &mut IndicationPaintCtx<'_>) {
        self.description.paint(&self.state, cx);
    }
}

#[derive(Default)]
pub(crate) struct Attachment {
    runtime: RefCell<Option<Box<dyn RuntimeIndication>>>,
    pending: Cell<bool>,
    animating: Cell<bool>,
}

impl Attachment {
    pub(crate) fn install(&self, description: Option<&IndicationValue>, now: f64) {
        let mut current = self.runtime.borrow_mut();
        self.pending.set(description.is_some() || current.is_some());
        if let Some(description) = description {
            description.0.clone().install(&mut current, now);
        } else if let Some(mut previous) = current.take() {
            previous.cancel(now);
        }
    }

    pub(crate) fn interact(&self, interaction: InteractionEvent, now: f64) {
        if let Some(current) = self.runtime.borrow_mut().as_mut() {
            current.interact(interaction, now);
            self.pending.set(true);
        }
    }

    pub(crate) fn needs_frame(&self) -> bool {
        self.pending.get() || self.animating.get()
    }

    pub(crate) fn advance(&self, frame: IndicationFrame) {
        let active = self
            .runtime
            .borrow_mut()
            .as_mut()
            .is_some_and(|runtime| runtime.advance(frame));
        self.pending.set(false);
        self.animating.set(active);
    }

    pub(crate) fn paint(&self, cx: &mut IndicationPaintCtx<'_>) {
        if let Some(runtime) = self.runtime.borrow().as_ref() {
            cx.list.push_clip(cx.rect, cx.corners);
            runtime.paint(cx);
            cx.list.pop_clip();
        }
    }
}

impl PressId {
    pub(super) fn next(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }
}
