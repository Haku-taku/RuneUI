use crate::tree::attributes::{Identity, Keyed, ParentElement};
use crate::tree::reference::ElementRef;

use super::{Child, Children, View, ViewKind};

/// A transparent content boundary whose focus policy is retained per mount.
///
/// Router settles entry, restoration and constraints against committed layout.
#[derive(Clone, Default)]
pub struct FocusScope {
    identity: Identity,
    policy: FocusScopePolicy,
    children: Children,
}

/// The focus destination requested on logical entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum InitialFocus {
    #[default]
    None,
    First,
    Target(ElementRef),
}

/// The destination to consider after logical removal.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum RestoreFocus {
    #[default]
    None,
    Previous,
    Target(ElementRef),
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct FocusScopePolicy {
    pub loop_focus: bool,
    pub contain_focus: bool,
    /// Stay dormant until a focus request lands inside, then Escape returns.
    pub explicit_entry: bool,
    pub initial_focus: InitialFocus,
    pub restore_focus: RestoreFocus,
}

impl FocusScope {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn loop_focus(mut self, enabled: bool) -> Self {
        self.policy.loop_focus = enabled;
        self
    }

    pub fn contain_focus(mut self, enabled: bool) -> Self {
        self.policy.contain_focus = enabled;
        self
    }

    /// Enter on a focus request and leave on Escape, restoring the invoker.
    ///
    /// A dormant scope does not take the initial focus when it mounts, so an
    /// always-present inner composite can wait for its owner's activation.
    pub fn explicit_entry(mut self, enabled: bool) -> Self {
        self.policy.explicit_entry = enabled;
        self
    }

    pub fn initial_focus(mut self, target: impl Into<InitialFocus>) -> Self {
        self.policy.initial_focus = target.into();
        self
    }

    pub fn restore_focus(mut self, target: impl Into<RestoreFocus>) -> Self {
        self.policy.restore_focus = target.into();
        self
    }
}

impl Keyed for FocusScope {
    fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }
}

impl ParentElement for FocusScope {
    fn push_child(&mut self, child: Child) {
        self.children.push(child);
    }
}

impl From<FocusScope> for View {
    fn from(value: FocusScope) -> Self {
        Self {
            kind: ViewKind::Focus(value.policy),
            identity: value.identity,
            children: value.children,
            ..Self::empty()
        }
    }
}

impl From<ElementRef> for InitialFocus {
    fn from(value: ElementRef) -> Self {
        Self::Target(value)
    }
}

impl From<&ElementRef> for InitialFocus {
    fn from(value: &ElementRef) -> Self {
        Self::Target(value.clone())
    }
}

impl From<ElementRef> for RestoreFocus {
    fn from(value: ElementRef) -> Self {
        Self::Target(value)
    }
}

impl From<&ElementRef> for RestoreFocus {
    fn from(value: &ElementRef) -> Self {
        Self::Target(value.clone())
    }
}
