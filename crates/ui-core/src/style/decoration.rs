use std::sync::Arc;

use crate::foundation::id::NodeId;
use crate::text::TextDecoration;

#[derive(Clone, Debug, PartialEq)]
pub struct DecorationPropagation {
    pub inherit_parent: bool,
    pub own: Option<TextDecoration>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DecorationOrigin {
    Live(NodeId),
    Frozen,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DecorationBinding {
    pub origin: DecorationOrigin,
    pub value: TextDecoration,
}

#[derive(Default)]
pub(crate) struct DecorationState {
    pub bindings: Arc<[DecorationBinding]>,
    pub samples: Arc<[TextDecoration]>,
}

impl DecorationState {
    pub fn resolve(&mut self, parent: &[DecorationBinding], own: Option<DecorationBinding>) {
        let expected = parent.iter().chain(own.iter());
        if self.bindings.iter().eq(expected.clone()) {
            return;
        }
        if !self
            .samples
            .iter()
            .eq(expected.clone().map(|binding| &binding.value))
        {
            self.samples = expected
                .clone()
                .map(|binding| binding.value.clone())
                .collect();
        }
        self.bindings = expected.cloned().collect();
    }
}
