//! Per-property transition lists and their lowering onto the engine's paint clocks.

use ui_core::{AnimSpec, Easing, PaintTransitions};

use crate::property::PropertyId;

/// What one transition entry applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionTarget {
    All,
    Property(PropertyId),
}

impl From<PropertyId> for TransitionTarget {
    fn from(property: PropertyId) -> Self {
        Self::Property(property)
    }
}

/// One CSS transition component: how long, along which curve, after a delay.
///
/// Durations and delays are seconds, as the engine's `AnimSpec` takes them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub duration: f32,
    pub easing: Easing,
    pub delay: f32,
}

impl Transition {
    pub const fn new(duration: f32, easing: Easing) -> Self {
        Self {
            duration,
            easing,
            delay: 0.0,
        }
    }

    pub const fn delayed(mut self, delay: f32) -> Self {
        self.delay = delay;
        self
    }

    const fn spec(self) -> AnimSpec {
        AnimSpec::new(self.duration, self.easing).delayed(self.delay)
    }
}

/// One target and the transition it travels on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionEntry {
    pub target: TransitionTarget,
    pub transition: Transition,
}

/// The `transition` property's value: entries in source order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransitionList {
    entries: Vec<TransitionEntry>,
}

impl TransitionList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, target: impl Into<TransitionTarget>, transition: Transition) {
        self.entries.push(TransitionEntry {
            target: target.into(),
            transition,
        });
    }

    pub fn entries(&self) -> &[TransitionEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The transition a property travels on: a specific entry beats `all`, and a later
    /// entry beats an earlier one.
    pub fn transition_for(&self, property: PropertyId) -> Option<Transition> {
        let mut all = None;
        let mut specific = None;
        for entry in &self.entries {
            match entry.target {
                TransitionTarget::All => all = Some(entry.transition),
                TransitionTarget::Property(target) if target == property => {
                    specific = Some(entry.transition);
                }
                TransitionTarget::Property(_) => {}
            }
        }
        specific.or(all)
    }

    /// The engine clocks this list starts, one per animatable property it covers.
    ///
    /// A property without an entry keeps no spec, so it applies at once.
    pub fn lower(&self) -> PaintTransitions {
        let mut transitions = PaintTransitions::NONE;
        for property in PropertyId::ALL {
            let Some(paint) = property.paint() else {
                continue;
            };
            if let Some(transition) = self.transition_for(*property) {
                transitions.set(paint, transition.spec());
            }
        }
        transitions
    }
}
