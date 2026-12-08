use super::Class;

/// Runtime-owned CSS classes for one lifecycle direction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StageClasses {
    /// Classes establishing the start state.
    pub from: Vec<Class>,
    /// Classes retained throughout the direction, usually declaring CSS transitions.
    pub active: Vec<Class>,
    /// Classes establishing the target state.
    pub to: Vec<Class>,
}

/// Enter and leave class declarations, independent of running transition state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransitionClasses {
    /// Classes applied when an element enters.
    pub enter: StageClasses,
    /// Classes applied when an element leaves.
    pub leave: StageClasses,
    pub(crate) appear: bool,
}

impl TransitionClasses {
    /// Creates the six `{prefix}-{enter|leave}-{from|active|to}` class tokens.
    pub fn named(prefix: &str) -> Self {
        let stage = |direction| StageClasses {
            from: vec![Class::of(&format!("{prefix}-{direction}-from"))],
            active: vec![Class::of(&format!("{prefix}-{direction}-active"))],
            to: vec![Class::of(&format!("{prefix}-{direction}-to"))],
        };
        Self::new(stage("enter"), stage("leave"))
    }

    /// Creates a declaration with custom class sets and initial appearance disabled.
    pub fn new(enter: StageClasses, leave: StageClasses) -> Self {
        Self {
            enter,
            leave,
            appear: false,
        }
    }

    /// Includes initial output in enter staging when enabled; defaults to false.
    pub fn appear(mut self, enabled: bool) -> Self {
        self.appear = enabled;
        self
    }
}
