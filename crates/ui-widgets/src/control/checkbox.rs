//! A checkbox under the retained view protocol.

use super::{ValueBinding, ValueRequest, activate_action};
use ui_core::EventHandler;
use ui_core::input::event::Semantics;
use ui_core::view::{Callback, Role};
use ui_core::{
    Component, ComponentInputs, Cx, Focusability, Identity, Interactive, NodeElement,
    ParentElement, RootAttributes, Signal, Styled, View,
};

/// The value of a checkbox: two states, or three when the caller opts in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckState {
    #[default]
    Unchecked,
    Checked,
    Indeterminate,
}

impl CheckState {
    /// What a click produces.
    ///
    /// A three-state box walks the full cycle; a two-state box treats the
    /// indeterminate value as "not checked yet" and moves to `Checked`, which is
    /// what a partially selected parent does when its children are all chosen.
    pub fn next(self, tri_state: bool) -> Self {
        match self {
            Self::Unchecked => Self::Checked,
            Self::Checked if tri_state => Self::Indeterminate,
            Self::Checked => Self::Unchecked,
            Self::Indeterminate if tri_state => Self::Unchecked,
            Self::Indeterminate => Self::Checked,
        }
    }
}

/// One checkbox: a caller-owned state, a box, a mark and caller children.
///
/// The control owns activation, keyboard support and disabled semantics. It
/// emits the part classes `box` and `mark` under its own root, then appends the
/// caller's children (normally a label). Appearance stays in the stylesheet;
/// the engine exposes the state as `:checked` and `:indeterminate`.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Checkbox {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(children, slots)]
    inputs: ComponentInputs,
    #[ui(events)]
    state: ValueBinding<CheckState>,
    tri_state: bool,
    disabled: bool,
    read_only: bool,
    enter_activates: bool,
}

impl Checkbox {
    /// A two-state checkbox over `state`.
    pub fn new(state: Signal<CheckState>) -> Self {
        Self::with_binding(ValueBinding::Bound(state))
    }

    pub fn controlled(
        state: CheckState,
        request: impl Fn(ValueRequest<CheckState>) + 'static,
    ) -> Self {
        Self::with_binding(ValueBinding::Controlled {
            value: state,
            request: EventHandler::new(request),
        })
    }

    fn with_binding(state: ValueBinding<CheckState>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            inputs: ComponentInputs::default(),
            state,
            tri_state: false,
            disabled: false,
            read_only: false,
            enter_activates: false,
        }
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Compatibility for consumers whose checkbox also accepts Enter.
    pub fn enter_activates(mut self, enter_activates: bool) -> Self {
        self.enter_activates = enter_activates;
        self
    }

    /// Walk all three values instead of toggling two.
    pub fn tri_state(mut self, tri_state: bool) -> Self {
        self.tri_state = tri_state;
        self
    }

    /// An inert checkbox: the engine removes it from focus and drops its input,
    /// while the box still paints its value.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for Checkbox {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let state = self.state.get();
        let mark = if state == CheckState::Indeterminate {
            "–"
        } else {
            "✓"
        };
        let mut root = ui_core::div()
            .row()
            .cross_align(0.0)
            .cross_pos(0.5)
            .class("ui-checkbox")
            .role(Role::CHECKBOX)
            .checked(state == CheckState::Checked)
            .indeterminate(state == CheckState::Indeterminate)
            .focusability(Focusability::Sequential)
            .unavailable(self.disabled)
            .semantics(Semantics {
                checked: Some(state == CheckState::Checked),
                mixed: Some(state == CheckState::Indeterminate),
                read_only: Some(self.read_only),
                ..Default::default()
            })
            .child(
                ui_core::div()
                    .class("box")
                    .child(ui_core::text(mark).class("mark")),
            );
        let tri_state = self.tri_state;
        let read_only = self.read_only;
        let binding = self.state.clone();
        root = activate_action(
            root,
            true,
            self.enter_activates,
            "ui.checkbox.activate",
            Callback::new(move |activation| {
                if !read_only {
                    binding.activate(activation, |state| state.next(tri_state));
                }
            }),
        );
        root.child(cx.children())
    }
}

#[cfg(test)]
mod tests {
    use super::CheckState;

    #[test]
    fn a_two_state_box_toggles_and_a_three_state_box_walks_the_cycle() {
        assert_eq!(CheckState::Unchecked.next(false), CheckState::Checked);
        assert_eq!(CheckState::Checked.next(false), CheckState::Unchecked);
        assert_eq!(
            CheckState::Indeterminate.next(false),
            CheckState::Checked,
            "a partial parent becomes fully checked first"
        );
        assert_eq!(CheckState::Unchecked.next(true), CheckState::Checked);
        assert_eq!(CheckState::Checked.next(true), CheckState::Indeterminate);
        assert_eq!(CheckState::Indeterminate.next(true), CheckState::Unchecked);
    }
}
