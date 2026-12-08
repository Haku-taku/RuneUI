//! A compact visual presentation of an exclusive choice group.

use ui_core::{Component, Cx, Id, Identity, RootAttributes, Signal, View};

use super::{RadioGroup, RadioItem, ValueRequest};

/// One stable choice in a [`Segmented`] control.
pub type SegmentItem = RadioItem;

/// A single-selection segmented control sharing RadioGroup's input protocol.
#[derive(Clone, PartialEq, ui_core::Component)]
pub struct Segmented {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    #[ui(events)]
    group: RadioGroup,
}

impl Segmented {
    pub fn bound(
        name: impl Into<String>,
        selected: Signal<Option<Id>>,
        items: impl IntoIterator<Item = SegmentItem>,
    ) -> Self {
        Self::with_group(RadioGroup::bound(name, selected, items))
    }

    pub fn controlled(
        name: impl Into<String>,
        selected: Option<Id>,
        items: impl IntoIterator<Item = SegmentItem>,
        request: impl Fn(ValueRequest<Option<Id>>) + 'static,
    ) -> Self {
        Self::with_group(RadioGroup::controlled(name, selected, items, request))
    }

    fn with_group(group: RadioGroup) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            group: group.segmented(),
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.group = self.group.disabled(disabled);
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.group = self.group.read_only(read_only);
        self
    }
}

impl Component for Segmented {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        self.group.clone()
    }
}
