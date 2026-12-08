//! A multiline field over the engine's independently usable text input.

use ui_core::input::edit::{EditDecision, EditProposal, EditorKeymap, TextEditor};
use ui_core::input::ime::ContentPurpose;
use ui_core::{
    Component, Cx, Identity, Interactive, NodeElement, RootAttributes, Signal, TextInput, View,
};

/// A styled multiline editor with no additional container or editing state.
///
/// Use `ui_core::TextInput` directly for undecorated editing. Both controls can
/// bind the same caller-owned editor; display/edit transitions remain the owner's.
#[derive(PartialEq, ui_core::Component)]
pub struct TextArea {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    input: TextInput,
}

impl TextArea {
    /// Bind the sole editing model, including its selection and undo history.
    pub fn new(editor: Signal<TextEditor>) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            input: TextInput::new()
                .editor(editor)
                .multiline(true)
                .class("ui-text-field")
                .class("ui-text-area"),
        }
    }

    /// Observe accepted text edits; this setter replaces the previous callback.
    pub fn on_input(mut self, action: impl Fn(String) + 'static) -> Self {
        self.input = self.input.on_input(action);
        self
    }

    /// Show localized prompt text while the editor is empty.
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.input = self.input.placeholder(placeholder);
        self
    }

    /// Preserve selection and copying while preventing user edits.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.input = self.input.read_only(read_only);
        self
    }

    /// Remove the field from input and focus routing while keeping its content.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.root = self.root.disabled(disabled);
        self
    }

    /// Configure the existing editor command map.
    pub fn editor_keymap(mut self, keymap: EditorKeymap) -> Self {
        self.input = self.input.editor_keymap(keymap);
        self
    }

    /// State the native input-method purpose independently of text visibility.
    pub fn input_purpose(mut self, purpose: ContentPurpose) -> Self {
        self.input = self.input.input_purpose(purpose);
        self
    }

    /// Override masking; otherwise the input purpose supplies the default.
    pub fn obscured(mut self, obscured: bool) -> Self {
        self.input = self.input.obscured(obscured);
        self
    }

    /// Filter a synchronous edit through the engine's existing transaction.
    pub fn input_filter(
        mut self,
        filter: impl Fn(&EditProposal<'_>) -> EditDecision + 'static,
    ) -> Self {
        self.input = self.input.input_filter(filter);
        self
    }
}

impl Component for TextArea {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        self.input.clone()
    }
}
