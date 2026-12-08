//! Per-property transition lists and their lowering onto the engine's paint clocks.

use ui_core::text::TextTransitions;
use ui_core::{AnimSpec, Easing, LayoutTransitions, PaintTransitions};

use crate::property::PropertyId;

/// CSS's initial timing function, `cubic-bezier(0.25, 0.1, 0.25, 1)`.
pub const EASE: Easing = Easing::Cubic(0.25, 0.1, 0.25, 1.0);

/// A shorthand whose animatable longhands share one transition entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionShorthand {
    Border,
    Outline,
    Gap,
    Inset,
    Flex,
}

impl TransitionShorthand {
    /// Whether this shorthand expands to `property`.
    pub const fn contains(self, property: PropertyId) -> bool {
        match self {
            Self::Border => matches!(property, PropertyId::BorderWidth | PropertyId::BorderColor),
            Self::Outline => {
                matches!(
                    property,
                    PropertyId::OutlineWidth | PropertyId::OutlineColor
                )
            }
            Self::Gap => matches!(property, PropertyId::RowGap | PropertyId::ColumnGap),
            Self::Inset => matches!(
                property,
                PropertyId::Top | PropertyId::Right | PropertyId::Bottom | PropertyId::Left
            ),
            Self::Flex => matches!(
                property,
                PropertyId::FlexGrow | PropertyId::FlexShrink | PropertyId::FlexBasis
            ),
        }
    }
}

/// What one transition entry applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionTarget {
    All,
    Property(PropertyId),
    Shorthand(TransitionShorthand),
}

impl From<PropertyId> for TransitionTarget {
    fn from(property: PropertyId) -> Self {
        Self::Property(property)
    }
}

impl From<TransitionShorthand> for TransitionTarget {
    fn from(shorthand: TransitionShorthand) -> Self {
        Self::Shorthand(shorthand)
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

/// The `transition-property` longhand: the targets an animation may run on.
///
/// The initial value is `all`, which cannot be a plain list because it names every
/// property the engine can animate; `none` is a declared empty list.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionProperties {
    all: bool,
    targets: Vec<TransitionTarget>,
}

impl TransitionProperties {
    /// The initial value: every animatable property.
    pub const fn all() -> Self {
        Self {
            all: true,
            targets: Vec::new(),
        }
    }

    /// A declared `none`.
    pub const fn none() -> Self {
        Self {
            all: false,
            targets: Vec::new(),
        }
    }

    pub fn from_targets(targets: impl IntoIterator<Item = TransitionTarget>) -> Self {
        let targets: Vec<TransitionTarget> = targets.into_iter().collect();
        Self {
            all: false,
            targets,
        }
    }

    pub fn push(&mut self, target: TransitionTarget) {
        self.all = false;
        self.targets.push(target);
    }

    /// The targets in source order; `all` yields one entry, `none` yields none.
    pub fn targets(&self) -> impl Iterator<Item = TransitionTarget> + '_ {
        let all = self.all.then_some(TransitionTarget::All);
        all.into_iter().chain(self.targets.iter().copied())
    }

    pub fn is_empty(&self) -> bool {
        !self.all && self.targets.is_empty()
    }
}

impl Default for TransitionProperties {
    fn default() -> Self {
        Self::all()
    }
}

impl From<TransitionTarget> for TransitionProperties {
    fn from(target: TransitionTarget) -> Self {
        Self::from_targets([target])
    }
}

impl From<PropertyId> for TransitionProperties {
    fn from(property: PropertyId) -> Self {
        Self::from_targets([TransitionTarget::Property(property)])
    }
}

/// A comma-separated list of times in seconds.
///
/// The lists of the four longhands line up by index; a shorter list repeats, and
/// an empty list reads as zero, which keeps the initial `0s` a const value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransitionTimes(Vec<f32>);

impl TransitionTimes {
    /// The initial `0s`: an empty list reads as zero at every index.
    pub const ZERO: Self = Self(Vec::new());

    pub fn from_times(times: impl IntoIterator<Item = f32>) -> Self {
        Self(times.into_iter().collect())
    }

    pub fn push(&mut self, seconds: f32) {
        self.0.push(seconds);
    }

    /// The entry for `index`, cycling when the list is shorter; `0s` when empty.
    pub fn at(&self, index: usize) -> f32 {
        if self.0.is_empty() {
            return 0.0;
        }
        self.0[index % self.0.len()]
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_slice(&self) -> &[f32] {
        &self.0
    }
}

impl From<f32> for TransitionTimes {
    fn from(seconds: f32) -> Self {
        Self(vec![seconds])
    }
}

/// A comma-separated list of timing functions, repeated like [`TransitionTimes`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransitionEasings(Vec<Easing>);

impl TransitionEasings {
    /// The initial `ease`: an empty list reads as `ease` at every index.
    pub const INITIAL: Self = Self(Vec::new());

    pub fn from_easings(easings: impl IntoIterator<Item = Easing>) -> Self {
        Self(easings.into_iter().collect())
    }

    pub fn push(&mut self, easing: Easing) {
        self.0.push(easing);
    }

    /// The entry for `index`, cycling when the list is shorter; `ease` when empty.
    pub fn at(&self, index: usize) -> Easing {
        if self.0.is_empty() {
            return EASE;
        }
        self.0[index % self.0.len()]
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_slice(&self) -> &[Easing] {
        &self.0
    }
}

impl From<Easing> for TransitionEasings {
    fn from(easing: Easing) -> Self {
        Self(vec![easing])
    }
}

/// One target and the transition it travels on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionEntry {
    pub target: TransitionTarget,
    pub transition: Transition,
}

/// The four longhand values a transition list states.
///
/// A shorthand expands into these; each longhand cascades on its own, so a later
/// `transition-duration` replaces only the durations a shorthand stated.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransitionComponents {
    pub properties: TransitionProperties,
    pub durations: TransitionTimes,
    pub easings: TransitionEasings,
    pub delays: TransitionTimes,
}

impl TransitionComponents {
    /// One entry per property, its time, curve and delay taken by index.
    pub fn list(&self) -> TransitionList {
        let mut list = TransitionList::new();
        for (index, target) in self.properties.targets().enumerate() {
            list.push(
                target,
                Transition {
                    duration: self.durations.at(index),
                    easing: self.easings.at(index),
                    delay: self.delays.at(index),
                },
            );
        }
        list
    }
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

    /// The longhand components this list states, as its shorthand would.
    pub fn components(&self) -> TransitionComponents {
        let mut components = TransitionComponents {
            properties: TransitionProperties::none(),
            ..TransitionComponents::default()
        };
        for entry in &self.entries {
            components.properties.push(entry.target);
            components.durations.push(entry.transition.duration);
            components.easings.push(entry.transition.easing);
            components.delays.push(entry.transition.delay);
        }
        components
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
                TransitionTarget::Shorthand(shorthand) if shorthand.contains(property) => {
                    specific = Some(entry.transition);
                }
                TransitionTarget::Property(_) => {}
                TransitionTarget::Shorthand(_) => {}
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

    /// The text-metric clocks this list starts, one per animatable metric it covers.
    ///
    /// A metric travels by changing the measured block, so it takes its own channel: a
    /// list that names only paint properties leaves every metric applying at once.
    pub fn lower_text(&self) -> TextTransitions {
        let mut transitions = TextTransitions::NONE;
        for property in PropertyId::ALL {
            let Some(text) = property.text() else {
                continue;
            };
            if let Some(transition) = self.transition_for(*property) {
                transitions.set(text, transition.spec());
            }
        }
        transitions
    }

    /// The layout clocks this list starts, one per animatable layout property it covers.
    pub fn lower_layout(&self) -> LayoutTransitions {
        let mut transitions = LayoutTransitions::NONE;
        for property in PropertyId::ALL {
            let Some(layout) = property.layout() else {
                continue;
            };
            if let Some(transition) = self.transition_for(*property) {
                transitions.set(layout, transition.spec());
            }
        }
        transitions
    }
}
