//! Text-metric transitions: values whose change re-measures text instead of only repainting it.
//!
//! A text metric travels on its own clock like a paint value, but applying it changes the
//! measured block, so the advancing pass reports the layout dirty. A descendant that
//! inherits a metric reads its parent's current value rather than the declared target.

use crate::foundation::id::Id;
use crate::reactive::anim::{AnimSpec, AnimStore};
use crate::style::TextStyleValues;
use crate::text::{LineHeight, Weight};

const PROPERTY_COUNT: usize = 6;

/// One animatable text metric.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextProperty {
    Size,
    Weight,
    LetterSpacing,
    WordSpacing,
    LineHeight,
    Indent,
}

impl TextProperty {
    pub const ALL: [Self; PROPERTY_COUNT] = [
        Self::Size,
        Self::Weight,
        Self::LetterSpacing,
        Self::WordSpacing,
        Self::LineHeight,
        Self::Indent,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Size => 0,
            Self::Weight => 1,
            Self::LetterSpacing => 2,
            Self::WordSpacing => 3,
            Self::LineHeight => 4,
            Self::Indent => 5,
        }
    }

    /// Stable animation-key salt; never derived from the variant order.
    pub const fn salt(self) -> u64 {
        match self {
            Self::Size => 0x1f8b_9a7c_2d4e_6a01,
            Self::Weight => 0x2c6d_4e8f_1a93_b705,
            Self::LetterSpacing => 0x3a1e_7b5d_9c28_40f6,
            Self::WordSpacing => 0x4b70_1c3e_8d56_92a8,
            Self::LineHeight => 0x5d92_8f1a_6b73_c41e,
            Self::Indent => 0x6e84_a2b7_3f19_d05c,
        }
    }

    pub fn differs(self, a: &TextMetrics, b: &TextMetrics) -> bool {
        match self {
            Self::Size => a.size != b.size,
            Self::Weight => a.weight != b.weight,
            Self::LetterSpacing => a.letter_spacing != b.letter_spacing,
            Self::WordSpacing => a.word_spacing != b.word_spacing,
            Self::LineHeight => a.line_height != b.line_height,
            Self::Indent => a.indent != b.indent,
        }
    }

    fn copy(self, destination: &mut TextMetrics, source: &TextMetrics) {
        match self {
            Self::Size => destination.size = source.size,
            Self::Weight => destination.weight = source.weight,
            Self::LetterSpacing => destination.letter_spacing = source.letter_spacing,
            Self::WordSpacing => destination.word_spacing = source.word_spacing,
            Self::LineHeight => destination.line_height = source.line_height,
            Self::Indent => destination.indent = source.indent,
        }
    }

    /// Move `current` toward `target` by one frame; returns whether the metric still travels.
    fn travel(
        self,
        store: &mut AnimStore,
        node: Id,
        current: &mut TextMetrics,
        target: &TextMetrics,
        spec: AnimSpec,
        now: f64,
    ) -> bool {
        let key = node.with(self.salt());
        match self {
            Self::Size => match travel_float(key, store, current.size, target.size, spec, now) {
                Some((value, travelling)) => {
                    current.size = Some(value);
                    travelling
                }
                None => {
                    current.size = target.size;
                    false
                }
            },
            Self::LetterSpacing => {
                match travel_float(
                    key,
                    store,
                    current.letter_spacing,
                    target.letter_spacing,
                    spec,
                    now,
                ) {
                    Some((value, travelling)) => {
                        current.letter_spacing = Some(value);
                        travelling
                    }
                    None => {
                        current.letter_spacing = target.letter_spacing;
                        false
                    }
                }
            }
            Self::WordSpacing => {
                match travel_float(
                    key,
                    store,
                    current.word_spacing,
                    target.word_spacing,
                    spec,
                    now,
                ) {
                    Some((value, travelling)) => {
                        current.word_spacing = Some(value);
                        travelling
                    }
                    None => {
                        current.word_spacing = target.word_spacing;
                        false
                    }
                }
            }
            Self::Indent => {
                match travel_float(key, store, current.indent, target.indent, spec, now) {
                    Some((value, travelling)) => {
                        current.indent = Some(value);
                        travelling
                    }
                    None => {
                        current.indent = target.indent;
                        false
                    }
                }
            }
            Self::Weight => {
                let (Some(from), Some(to)) = (current.weight, target.weight) else {
                    current.weight = target.weight;
                    return false;
                };
                let value = store.travel(key, from.0 as f32, to.0 as f32, spec, now);
                let rounded = Weight(value.round().clamp(1.0, 1000.0) as u16);
                current.weight = Some(rounded);
                rounded != to
            }
            Self::LineHeight => {
                let (Some(from), Some(to)) = (current.line_height, target.line_height) else {
                    current.line_height = target.line_height;
                    return false;
                };
                match (from, to) {
                    (LineHeight::Factor(from), LineHeight::Factor(to)) => {
                        let value = store.travel(key, from, to, spec, now);
                        current.line_height = Some(LineHeight::Factor(value));
                        value != to
                    }
                    (LineHeight::Px(from), LineHeight::Px(to)) => {
                        let value = store.travel(key, from, to, spec, now);
                        current.line_height = Some(LineHeight::Px(value));
                        value != to
                    }
                    _ => {
                        current.line_height = target.line_height;
                        false
                    }
                }
            }
        }
    }

    /// Drop this metric's animation entry for `node`.
    pub fn forget(self, store: &mut AnimStore, node: Id) {
        store.forget(node.with(self.salt()));
    }
}

fn travel_float(
    key: Id,
    store: &mut AnimStore,
    from: Option<f32>,
    to: Option<f32>,
    spec: AnimSpec,
    now: f64,
) -> Option<(f32, bool)> {
    let (Some(from), Some(to)) = (from, to) else {
        return None;
    };
    let value = store.travel(key, from, to, spec, now);
    Some((value, value != to))
}

/// One value per animatable text metric; `None` means the cascade does not override it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextMetrics {
    pub size: Option<f32>,
    pub weight: Option<Weight>,
    pub letter_spacing: Option<f32>,
    pub word_spacing: Option<f32>,
    pub line_height: Option<LineHeight>,
    pub indent: Option<f32>,
}

impl TextMetrics {
    /// The metrics a lowered text style states.
    pub fn of(values: &TextStyleValues) -> Self {
        Self {
            size: values.size,
            weight: values.weight,
            letter_spacing: values.letter_spacing,
            word_spacing: values.word_spacing,
            line_height: values.line_height,
            indent: values.indent,
        }
    }

    /// Adopt one metric from `parent`, for a descendant that inherits it.
    pub fn inherit(&mut self, property: TextProperty, parent: &Self) {
        property.copy(self, parent);
    }

    /// Whether this metrics set states `property` at all.
    pub fn has(self, property: TextProperty) -> bool {
        match property {
            TextProperty::Size => self.size.is_some(),
            TextProperty::Weight => self.weight.is_some(),
            TextProperty::LetterSpacing => self.letter_spacing.is_some(),
            TextProperty::WordSpacing => self.word_spacing.is_some(),
            TextProperty::LineHeight => self.line_height.is_some(),
            TextProperty::Indent => self.indent.is_some(),
        }
    }

    fn snapshot(&self, property: TextProperty) -> Self {
        let mut picked = Self::default();
        property.copy(&mut picked, self);
        picked
    }
}

/// The metrics one node declares travel on; a metric without a spec applies at once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextTransitions {
    specs: [Option<AnimSpec>; PROPERTY_COUNT],
}

impl TextTransitions {
    pub const NONE: Self = Self {
        specs: [None; PROPERTY_COUNT],
    };

    pub fn set(&mut self, property: TextProperty, spec: AnimSpec) {
        self.specs[property.index()] = Some(spec);
    }

    pub fn get(&self, property: TextProperty) -> Option<AnimSpec> {
        self.specs[property.index()]
    }

    pub const fn is_empty(&self) -> bool {
        let mut i = 0;
        while i < PROPERTY_COUNT {
            if self.specs[i].is_some() {
                return false;
            }
            i += 1;
        }
        true
    }
}

/// The displayed and declared text metrics of one retained node, plus its legs in flight.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextState {
    pub current: TextMetrics,
    pub target: TextMetrics,
    specs: [Option<AnimSpec>; PROPERTY_COUNT],
    owners: [Option<std::rc::Rc<()>>; PROPERTY_COUNT],
}

impl TextState {
    /// A node starts at what its first declaration states.
    pub fn at(metrics: TextMetrics) -> Self {
        Self {
            current: metrics,
            target: metrics,
            specs: [None; PROPERTY_COUNT],
            owners: Default::default(),
        }
    }

    pub fn active(&self) -> bool {
        self.specs.iter().any(Option::is_some)
    }

    pub fn spec(&self, property: TextProperty) -> Option<AnimSpec> {
        self.specs[property.index()]
    }

    pub fn set_spec(&mut self, property: TextProperty, spec: Option<AnimSpec>) {
        self.owners[property.index()] = None;
        self.specs[property.index()] = spec;
    }

    /// Start or retarget `property` at the current declaration.
    pub fn retarget(&mut self, property: TextProperty, target: &TextMetrics, spec: AnimSpec) {
        self.owners[property.index()] = None;
        property.copy(&mut self.target, target);
        self.specs[property.index()] = Some(spec);
    }

    /// Let `property` land on the declaration at once.
    pub fn snap(&mut self, property: TextProperty, target: &TextMetrics) {
        property.copy(&mut self.current, target);
        property.copy(&mut self.target, target);
        self.set_spec(property, None);
    }

    pub(crate) fn claim(&mut self, property: TextProperty, owner: &std::rc::Rc<()>) {
        if self.spec(property).is_some() && property.differs(&self.current, &self.target) {
            self.owners[property.index()] = Some(std::rc::Rc::clone(owner));
        }
    }

    pub(crate) fn owned_by(&self, owner: &std::rc::Rc<()>) -> bool {
        self.owners
            .iter()
            .flatten()
            .any(|token| std::rc::Rc::ptr_eq(token, owner))
    }

    /// Move every travelling metric one step toward its target.
    ///
    /// A metric that lands drops its spec and its stored leg, so a settled node asks for
    /// no further frame.
    pub fn advance(&mut self, store: &mut AnimStore, node: Id, now: f64) -> bool {
        for property in TextProperty::ALL {
            let Some(spec) = self.spec(property) else {
                continue;
            };
            let target = self.target.snapshot(property);
            if property.travel(store, node, &mut self.current, &target, spec, now) {
                continue;
            }
            self.set_spec(property, None);
            property.forget(store, node);
        }
        self.active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reactive::anim::Easing;

    #[test]
    fn a_metric_travels_on_its_own_clock_and_lands_removed() {
        let spec = AnimSpec::new(1.0, Easing::Linear);
        let node = Id::str("text");
        let mut store = AnimStore::new();
        let mut state = TextState::at(TextMetrics {
            size: Some(10.0),
            letter_spacing: Some(0.0),
            word_spacing: Some(0.0),
            ..TextMetrics::default()
        });
        let target = TextMetrics {
            size: Some(20.0),
            letter_spacing: Some(2.0),
            word_spacing: Some(4.0),
            ..TextMetrics::default()
        };
        state.retarget(TextProperty::Size, &target, spec);
        state.retarget(TextProperty::LetterSpacing, &target, spec);
        state.retarget(TextProperty::WordSpacing, &target, spec);
        assert!(
            state.advance(&mut store, node, 0.0),
            "the first tick commits the leg at the value it shows"
        );
        assert!(state.advance(&mut store, node, 0.25));
        assert_eq!(state.current.size, Some(12.5));
        assert_eq!(state.current.letter_spacing, Some(0.5));
        assert_eq!(state.current.word_spacing, Some(1.0));
        assert!(state.advance(&mut store, node, 0.5));
        assert_eq!(state.current.size, Some(15.0));
        assert_eq!(state.current.letter_spacing, Some(1.0));
        assert_eq!(state.current.word_spacing, Some(2.0));
        state.set_spec(TextProperty::LetterSpacing, None);
        assert!(!state.advance(&mut store, node, 1.5));
        assert_eq!(state.current.size, Some(20.0));
        assert!(!state.advance(&mut store, node, 2.0));
    }

    /// `line-height: normal` has no number to blend, so it switches at once.
    #[test]
    fn an_incompatible_line_height_switches_instead_of_blending() {
        let spec = AnimSpec::new(1.0, Easing::Linear);
        let node = Id::str("text");
        let mut store = AnimStore::new();
        let mut state = TextState::at(TextMetrics {
            line_height: Some(LineHeight::Normal),
            ..TextMetrics::default()
        });
        let target = TextMetrics {
            line_height: Some(LineHeight::Factor(1.5)),
            ..TextMetrics::default()
        };
        state.retarget(TextProperty::LineHeight, &target, spec);
        assert!(
            !state.advance(&mut store, node, 0.25),
            "an unblendable value is already at its declaration"
        );
        assert_eq!(state.current.line_height, Some(LineHeight::Factor(1.5)));
        assert!(!state.active());
    }
}
