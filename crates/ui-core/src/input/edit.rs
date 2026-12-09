//! Committed editing transactions and temporary input-method composition.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use crate::input::event::{Event, Key, Modifiers};
use crate::input::ime::{ImeUpdate, Preedit, SurroundingDelete};
use crate::reactive::signal::Signal;
use crate::render::selection::TextSelection;
use crate::text::{grapheme, text_input};

mod command;
mod display;
pub use command::{EditorCommand, EditorKeymap, TextMovement};
pub use display::EditorDisplay;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditingValue {
    pub text: String,
    pub selection: TextSelection,
}

/// A candidate replacement. Offsets refer to `before`, except `selection`.
pub struct EditProposal<'a> {
    pub before: &'a EditingValue,
    pub range: Range<usize>,
    pub text: &'a str,
    pub after: &'a EditingValue,
}

pub enum EditDecision {
    Accept,
    Reject,
    Replace(EditingValue),
}

pub type InputFilter = Rc<dyn Fn(&EditProposal<'_>) -> EditDecision>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditOutcome {
    pub changed: bool,
    pub committed: bool,
    pub rejected: bool,
}

#[derive(Clone, Debug)]
pub struct EditStamp {
    pub node: crate::NodeId,
    pub revision: u64,
    model_version: u64,
    configuration: u64,
    binding: Rc<EditorBinding>,
}

impl PartialEq for EditStamp {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node
            && self.revision == other.revision
            && self.model_version == other.model_version
            && self.configuration == other.configuration
            && Rc::ptr_eq(&self.binding, &other.binding)
    }
}

impl Eq for EditStamp {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEditStatus {
    Applied,
    Unchanged,
    Rejected,
    Superseded,
    InvalidTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputEditResult {
    pub owner: crate::Id,
    pub status: InputEditStatus,
}

#[derive(Clone, Debug)]
struct Composition {
    selection: TextSelection,
    preedit: Preedit,
}

/// One editing model; applications may keep it in a signal independently of a node.
#[derive(Clone, Debug)]
pub struct TextEditor {
    value: EditingValue,
    composition: Option<Composition>,
    revision: u64,
    ime_reset_revision: u64,
    undo: Vec<Rc<EditingValue>>,
    redo: Vec<Rc<EditingValue>>,
}

impl TextEditor {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            value: EditingValue {
                selection: TextSelection::collapsed(text.len()),
                text,
            },
            composition: None,
            revision: 0,
            ime_reset_revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn value(&self) -> &EditingValue {
        &self.value
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn ime_reset_revision(&self) -> u64 {
        self.ime_reset_revision
    }

    pub fn preedit(&self) -> Option<&Preedit> {
        self.composition
            .as_ref()
            .map(|composition| &composition.preedit)
    }

    pub fn set_selection(&mut self, selection: TextSelection) -> bool {
        let selection = clamp_selection(&self.value.text, selection);
        let cancelled = self.composition.take().is_some();
        if self.value.selection == selection && !cancelled {
            return false;
        }
        self.value.selection = selection;
        self.ime_reset_revision += 1;
        self.revision += 1;
        true
    }

    /// An identical external value acknowledges the buffer without cancelling composition.
    pub fn set_text(&mut self, text: impl Into<String>) -> bool {
        let text = text.into();
        if self.value.text == text {
            return false;
        }
        let selection = clamp_selection(&text, self.value.selection);
        self.ime_reset_revision += 1;
        self.install(EditingValue { text, selection });
        true
    }

    pub fn set_preedit(&mut self, preedit: Option<Preedit>) -> bool {
        let preedit = preedit
            .filter(|preedit| !preedit.is_empty())
            .map(|mut preedit| {
                preedit.cursor = text_input::clamp(&preedit.text, preedit.cursor);
                preedit
            });
        if self.preedit() == preedit.as_ref() {
            return false;
        }
        self.composition = preedit.map(|preedit| Composition {
            selection: self
                .composition
                .as_ref()
                .map_or(self.value.selection, |held| held.selection),
            preedit,
        });
        self.revision += 1;
        true
    }

    pub fn commit(&mut self, text: &str, filter: Option<&InputFilter>) -> EditOutcome {
        let selected = self
            .composition
            .as_ref()
            .map_or(self.value.selection, |held| held.selection)
            .range();
        self.replace_value(selected, text, None, filter)
    }

    pub fn apply_ime(&mut self, update: &ImeUpdate, filter: Option<&InputFilter>) -> EditOutcome {
        let reset_before = self.ime_reset_revision;
        let selection = self
            .composition
            .as_ref()
            .map_or(self.value.selection, |held| held.selection);
        let selected = selection.range();
        let delete = update.delete.unwrap_or_default();
        let start = grapheme::snap(
            &self.value.text,
            selected.start.saturating_sub(delete.before),
        );
        let end = grapheme::ceil(
            &self.value.text,
            selected
                .end
                .saturating_add(delete.after)
                .min(self.value.text.len()),
        );
        let mut outcome =
            if update.commit.is_some() || start != selected.start || end != selected.end {
                let text = update
                    .commit
                    .as_deref()
                    .unwrap_or(&self.value.text[selected.clone()])
                    .to_owned();
                let next_selection = update.commit.is_none().then(|| {
                    TextSelection::new(
                        crate::TextPosition::new(
                            start + selection.anchor.offset - selected.start,
                            selection.anchor.affinity,
                        ),
                        crate::TextPosition::new(
                            start + selection.caret.offset - selected.start,
                            selection.caret.affinity,
                        ),
                    )
                });
                self.replace_value(start..end, &text, next_selection, filter)
            } else {
                EditOutcome::default()
            };
        if !outcome.rejected && self.ime_reset_revision == reset_before {
            outcome.changed |= self.set_preedit(update.preedit.clone());
        }
        outcome
    }

    pub fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        selection: Option<TextSelection>,
        filter: Option<&InputFilter>,
    ) -> EditOutcome {
        let reset_before = self.ime_reset_revision;
        let outcome = self.replace_value(range, text, selection, filter);
        if outcome.changed && self.ime_reset_revision == reset_before {
            self.ime_reset_revision += 1;
        }
        outcome
    }

    fn replace_value(
        &mut self,
        range: Range<usize>,
        text: &str,
        selection: Option<TextSelection>,
        filter: Option<&InputFilter>,
    ) -> EditOutcome {
        let start = text_input::clamp(&self.value.text, range.start);
        let end = text_input::clamp(&self.value.text, range.end);
        let range = start.min(end)..start.max(end);
        let mut candidate = self.value.text.clone();
        candidate.replace_range(range.clone(), text);
        let selection = clamp_selection(
            &candidate,
            selection.unwrap_or(TextSelection::collapsed(range.start + text.len())),
        );
        let candidate = EditingValue {
            text: candidate,
            selection,
        };
        let decision = filter.map_or(EditDecision::Accept, |filter| {
            filter(&EditProposal {
                before: &self.value,
                range,
                text,
                after: &candidate,
            })
        });
        let cancelled = self.composition.take().is_some();
        let reset = match &decision {
            EditDecision::Accept => false,
            EditDecision::Reject => true,
            EditDecision::Replace(value) => value != &candidate,
        };
        if reset {
            self.ime_reset_revision += 1;
        }
        let mut candidate = match decision {
            EditDecision::Accept => candidate,
            EditDecision::Replace(value) => value,
            EditDecision::Reject => {
                self.revision += 1;
                return EditOutcome {
                    changed: true,
                    rejected: true,
                    ..EditOutcome::default()
                };
            }
        };
        candidate.selection = clamp_selection(&candidate.text, candidate.selection);
        let committed = candidate.text != self.value.text;
        let changed = candidate != self.value || cancelled || reset;
        if committed {
            self.install(candidate);
        } else if changed {
            self.value = candidate;
            self.revision += 1;
        }
        EditOutcome {
            changed,
            committed,
            rejected: false,
        }
    }

    pub fn delete(&mut self, backwards: bool, filter: Option<&InputFilter>) -> EditOutcome {
        let mut range = self.value.selection.range();
        if range.is_empty() {
            if backwards {
                range.start = grapheme::prev(&self.value.text, range.start);
            } else {
                range.end = grapheme::next(&self.value.text, range.end);
            }
        }
        self.replace(range, "", None, filter)
    }

    pub fn step_history(&mut self, redo: bool) -> EditOutcome {
        let next = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        let Some(next) = next else {
            let changed = self.composition.take().is_some();
            if changed {
                self.revision += 1;
                self.ime_reset_revision += 1;
            }
            return EditOutcome {
                changed,
                ..EditOutcome::default()
            };
        };
        let next = Rc::try_unwrap(next).unwrap_or_else(|value| (*value).clone());
        let before = Rc::new(std::mem::replace(&mut self.value, next));
        if redo {
            self.undo.push(before);
        } else {
            self.redo.push(before);
        }
        self.composition = None;
        self.revision += 1;
        self.ime_reset_revision += 1;
        EditOutcome {
            changed: true,
            committed: true,
            rejected: false,
        }
    }

    pub fn displayed(&self) -> (String, Option<Range<usize>>, usize) {
        let Some(composition) = &self.composition else {
            return (
                self.value.text.clone(),
                None,
                self.value.selection.caret.offset,
            );
        };
        let range = composition.selection.range();
        let mut text = self.value.text.clone();
        text.replace_range(range.clone(), &composition.preedit.text);
        let end = range.start + composition.preedit.text.len();
        (
            text,
            Some(range.start..end),
            range.start + composition.preedit.cursor,
        )
    }

    fn install(&mut self, next: EditingValue) {
        self.undo
            .push(Rc::new(std::mem::replace(&mut self.value, next)));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.composition = None;
        self.revision += 1;
    }
}

fn clamp_selection(text: &str, selection: TextSelection) -> TextSelection {
    TextSelection::new(
        crate::TextPosition::new(
            text_input::clamp(text, selection.anchor.offset),
            selection.anchor.affinity,
        ),
        crate::TextPosition::new(
            text_input::clamp(text, selection.caret.offset),
            selection.caret.affinity,
        ),
    )
}

/// The same editing service backed by node-local state or an application signal.
#[derive(Clone)]
pub struct Editor {
    storage: Storage,
    binding: Rc<EditorBinding>,
    pub(crate) filter: Option<InputFilter>,
    pub(crate) on_input: Option<Rc<dyn Fn(String)>>,
}

#[derive(Debug, Default)]
struct EditorBinding {
    focused: Cell<bool>,
    multiline: Cell<bool>,
    read_only: Cell<bool>,
    purpose: Cell<crate::input::ime::ContentPurpose>,
    obscured: Cell<Option<bool>>,
    configuration: Cell<u64>,
    keymap: RefCell<EditorKeymap>,
    display: RefCell<Option<((u64, u64), u64, Rc<EditorDisplay>)>>,
    committed_display: RefCell<Option<((u64, u64), u64, Rc<EditorDisplay>)>>,
}

#[derive(Clone)]
enum Storage {
    Local(Rc<RefCell<TextEditor>>),
    Signal(Signal<TextEditor>),
}

impl Editor {
    pub fn same_binding(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.binding, &other.binding)
    }
    pub(crate) fn local(text: &str) -> Self {
        Self {
            storage: Storage::Local(Rc::new(RefCell::new(TextEditor::new(text)))),
            binding: Rc::default(),
            filter: None,
            on_input: None,
        }
    }

    pub fn from_signal(signal: Signal<TextEditor>) -> Self {
        Self {
            storage: Storage::Signal(signal),
            binding: Rc::default(),
            filter: None,
            on_input: None,
        }
    }

    pub fn with<Result>(&self, read: impl FnOnce(&TextEditor) -> Result) -> Result {
        match &self.storage {
            Storage::Local(state) => read(&state.borrow()),
            Storage::Signal(state) => state.peek_with(read),
        }
    }

    pub fn focused(&self) -> bool {
        self.binding.focused.get()
    }

    pub fn multiline(&self) -> bool {
        self.binding.multiline.get()
    }

    pub fn purpose(&self) -> crate::input::ime::ContentPurpose {
        self.binding.purpose.get()
    }

    pub fn obscured(&self) -> bool {
        self.binding
            .obscured
            .get()
            .unwrap_or(self.purpose().sensitive())
    }

    pub fn sensitive(&self) -> bool {
        self.purpose().sensitive() || self.obscured()
    }

    pub fn configuration(&self) -> u64 {
        self.binding.configuration.get()
    }

    pub(crate) fn configure_display(
        &self,
        purpose: crate::input::ime::ContentPurpose,
        obscured: Option<bool>,
    ) {
        if self.binding.purpose.get() == purpose && self.binding.obscured.get() == obscured {
            return;
        }
        self.binding.purpose.set(purpose);
        self.binding.obscured.set(obscured);
        self.binding
            .configuration
            .set(self.configuration().wrapping_add(1));
        self.update(|editor| {
            editor.set_preedit(None);
            editor.ime_reset_revision += 1;
            editor.revision += 1;
        });
    }

    pub fn display(&self) -> Rc<EditorDisplay> {
        self.display_snapshot(true)
    }

    pub fn committed_display(&self) -> Rc<EditorDisplay> {
        self.display_snapshot(false)
    }

    fn display_snapshot(&self, composition: bool) -> Rc<EditorDisplay> {
        let version = self.version();
        let configuration = self.configuration();
        let cache = if composition {
            &self.binding.display
        } else {
            &self.binding.committed_display
        };
        if let Some((previous, settings, display)) = &*cache.borrow()
            && *previous == version
            && *settings == configuration
        {
            return Rc::clone(display);
        }
        let display = Rc::new(self.with(|editor| {
            EditorDisplay::new(editor, self.obscured(), self.multiline(), composition)
        }));
        *cache.borrow_mut() = Some((version, configuration, Rc::clone(&display)));
        display
    }

    pub(crate) fn set_multiline(&self, multiline: bool) {
        if self.binding.multiline.replace(multiline) != multiline {
            self.binding
                .configuration
                .set(self.configuration().wrapping_add(1));
        }
    }

    pub(crate) fn set_focused(&self, focused: bool) {
        if self.binding.focused.replace(focused) && !focused {
            self.update(|editor| editor.set_preedit(None));
        }
    }

    pub fn version(&self) -> (u64, u64) {
        let version = match &self.storage {
            Storage::Local(_) => 0,
            Storage::Signal(state) => state.version(),
        };
        (version, self.with(TextEditor::revision))
    }

    pub fn stamp(&self, node: crate::NodeId) -> EditStamp {
        let (model_version, revision) = self.version();
        EditStamp {
            node,
            revision,
            model_version,
            configuration: self.configuration(),
            binding: Rc::clone(&self.binding),
        }
    }

    pub fn update<Result>(&self, edit: impl FnOnce(&mut TextEditor) -> Result) -> Result {
        match &self.storage {
            Storage::Local(state) => edit(&mut state.borrow_mut()),
            Storage::Signal(state) => {
                let mut next = state.peek();
                let revision = next.revision();
                let result = edit(&mut next);
                if next.revision() != revision {
                    state.set(next);
                }
                result
            }
        }
    }

    pub fn read_only(&self) -> bool {
        self.binding.read_only.get()
    }

    pub(crate) fn set_read_only(&self, read_only: bool) {
        if self.binding.read_only.replace(read_only) != read_only {
            self.binding
                .configuration
                .set(self.configuration().wrapping_add(1));
            self.update(|editor| editor.set_preedit(None));
        }
    }

    pub fn command_result(&self, command: EditorCommand) -> crate::CommandResult {
        let changes_text = matches!(
            command,
            EditorCommand::Cut
                | EditorCommand::Paste
                | EditorCommand::Undo
                | EditorCommand::Redo
                | EditorCommand::Delete { .. }
                | EditorCommand::InsertNewline
                | EditorCommand::InsertTab
                | EditorCommand::AwaitText
        );
        if command == EditorCommand::Ambiguous
            || (self.read_only() && changes_text)
            || (self.with(|editor| editor.preedit().is_some())
                && !matches!(
                    command,
                    EditorCommand::Composition | EditorCommand::AwaitText
                ))
            || (self.sensitive() && matches!(command, EditorCommand::Copy | EditorCommand::Cut))
        {
            crate::CommandResult::Disabled
        } else {
            crate::CommandResult::Handled
        }
    }

    pub fn keymap(&self) -> EditorKeymap {
        self.binding.keymap.borrow().clone()
    }

    pub fn set_keymap(&self, keymap: EditorKeymap) {
        *self.binding.keymap.borrow_mut() = keymap;
    }

    /// Resolve once; the router and executor share this semantic result.
    pub fn command_for_key(&self, key: Key, modifiers: Modifiers) -> Option<EditorCommand> {
        let command = self.binding.keymap.borrow().resolve(key, modifiers);
        let text = matches!(key, Key::Char(_) | Key::Space)
            && !modifiers.ctrl
            && !modifiers.alt
            && !modifiers.logo;
        if self.with(|editor| editor.preedit().is_some()) {
            return if command.is_some()
                || text
                || matches!(key, Key::Enter | Key::Escape | Key::Tab)
            {
                Some(EditorCommand::Composition)
            } else {
                None
            };
        }
        match command {
            Some(EditorCommand::InsertNewline | EditorCommand::InsertTab) if !self.multiline() => {
                None
            }
            Some(EditorCommand::Move {
                movement: TextMovement::Line { .. } | TextMovement::Page { .. },
                ..
            }) if !self.multiline() => None,
            Some(command) => Some(command),
            None if text => Some(EditorCommand::AwaitText),
            None => None,
        }
    }

    pub fn handle(&self, event: &Event, modifiers: Modifiers) -> Option<EditOutcome> {
        if self.read_only()
            && matches!(
                event,
                Event::Text(_)
                    | Event::Ime(_)
                    | Event::Paste(_)
                    | Event::Preedit(_)
                    | Event::DeleteSurrounding { .. }
            )
        {
            return None;
        }
        let filter = self.filter.as_ref();
        let outcome = match event {
            Event::Ime(update) => {
                if self.multiline() {
                    self.update(|editor| editor.apply_ime(update, filter))
                } else {
                    let mut update = update.clone();
                    if let Some(commit) = &mut update.commit {
                        *commit = self.single_line(commit).into_owned();
                    }
                    self.update(|editor| editor.apply_ime(&update, filter))
                }
            }
            Event::Text(text) => {
                let text = self.single_line(text);
                self.update(|editor| editor.commit(&text, filter))
            }
            Event::Paste(crate::input::clipboard::ClipboardContent::Text(text)) => {
                let text = self.single_line(text);
                self.update(|editor| {
                    editor.replace(editor.value.selection.range(), &text, None, filter)
                })
            }
            Event::Preedit(preedit) => self.update(|editor| EditOutcome {
                changed: editor.set_preedit(preedit.clone()),
                ..EditOutcome::default()
            }),
            Event::DeleteSurrounding { before, after } => self.update(|editor| {
                editor.apply_ime(
                    &ImeUpdate {
                        delete: Some(SurroundingDelete {
                            before: *before,
                            after: *after,
                        }),
                        ..ImeUpdate::default()
                    },
                    filter,
                )
            }),
            Event::KeyPressed { key } | Event::KeyRepeated { key } => {
                return self.execute(self.command_for_key(*key, modifiers)?);
            }
            _ => return None,
        };
        self.notify(&outcome);
        Some(outcome)
    }

    fn single_line<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        if self.multiline() || !(text.contains('\r') || text.contains('\n')) {
            std::borrow::Cow::Borrowed(text)
        } else {
            std::borrow::Cow::Owned(
                text.chars()
                    .filter(|character| !matches!(character, '\r' | '\n'))
                    .collect(),
            )
        }
    }

    /// Execute model-only actions. Clipboard and visual navigation are host services.
    pub fn execute(&self, command: EditorCommand) -> Option<EditOutcome> {
        if self.command_result(command) == crate::CommandResult::Disabled {
            return None;
        }
        let filter = self.filter.as_ref();
        let outcome = match command {
            EditorCommand::InsertNewline => self.update(|editor| editor.commit("\n", filter)),
            EditorCommand::InsertTab => self.update(|editor| editor.commit("\t", filter)),
            EditorCommand::Delete { backwards, word } => self.update(|editor| {
                if !word {
                    return editor.delete(backwards, filter);
                }
                let mut range = editor.value.selection.range();
                if range.is_empty() {
                    let target = if self.sensitive() {
                        if backwards {
                            0
                        } else {
                            editor.value.text.len()
                        }
                    } else {
                        text_input::step_word(
                            &editor.value.text,
                            range.start,
                            if backwards { -1 } else { 1 },
                        )
                    };
                    if backwards {
                        range.start = target;
                    } else {
                        range.end = target;
                    }
                }
                editor.replace(range, "", None, filter)
            }),
            EditorCommand::Undo | EditorCommand::Redo => {
                self.update(|editor| editor.step_history(command == EditorCommand::Redo))
            }
            EditorCommand::SelectAll => self.update(|editor| EditOutcome {
                changed: editor.set_selection(TextSelection::new(0, editor.value.text.len())),
                ..EditOutcome::default()
            }),
            EditorCommand::Move { movement, extend } => self.update(|editor| {
                let selection = editor.value.selection;
                let (forward, word) = match movement {
                    TextMovement::Character { forward } => (forward, false),
                    TextMovement::Word { forward } => (forward, true),
                    TextMovement::LineEdge { end } | TextMovement::DocumentEdge { end } => {
                        let caret = if end { editor.value.text.len() } else { 0 }.into();
                        return EditOutcome {
                            changed: editor.set_selection(TextSelection::new(
                                if extend { selection.anchor } else { caret },
                                caret,
                            )),
                            ..EditOutcome::default()
                        };
                    }
                    TextMovement::Line { .. } | TextMovement::Page { .. } => {
                        return EditOutcome::default();
                    }
                };
                let caret = if !extend && !selection.is_collapsed() {
                    if !forward == (selection.anchor.offset < selection.caret.offset) {
                        selection.anchor
                    } else {
                        selection.caret
                    }
                } else {
                    let delta = if forward { 1 } else { -1 };
                    if word {
                        if self.sensitive() {
                            if forward { editor.value.text.len() } else { 0 }
                        } else {
                            text_input::step_word(&editor.value.text, selection.caret.offset, delta)
                        }
                    } else {
                        text_input::moved(&editor.value.text, selection.caret.offset, delta)
                    }
                    .into()
                };
                EditOutcome {
                    changed: editor.set_selection(TextSelection::new(
                        if extend { selection.anchor } else { caret },
                        caret,
                    )),
                    ..EditOutcome::default()
                }
            }),
            EditorCommand::Copy
            | EditorCommand::Cut
            | EditorCommand::Paste
            | EditorCommand::AwaitText
            | EditorCommand::Composition
            | EditorCommand::Ambiguous => return None,
            EditorCommand::MoveFocus { .. } => return None,
        };
        self.notify(&outcome);
        Some(outcome)
    }

    pub(crate) fn notify(&self, outcome: &EditOutcome) {
        if outcome.committed
            && let Some(callback) = &self.on_input
        {
            let text = self.with(|editor| editor.value.text.clone());
            callback(text);
        }
    }

    pub fn replace(
        &self,
        range: Range<usize>,
        text: &str,
        selection: Option<TextSelection>,
    ) -> EditOutcome {
        let outcome =
            self.update(|editor| editor.replace(range, text, selection, self.filter.as_ref()));
        self.notify(&outcome);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_line_editor_strips_line_breaks_from_text_paste_and_ime() {
        let service = Editor::local("ab");
        service.handle(&Event::Text("c\nd\r\ne".into()), Modifiers::default());
        assert_eq!(service.with(|editor| editor.value().text.clone()), "abcde");

        service.handle(
            &Event::Paste(crate::input::clipboard::ClipboardContent::Text(
                "f\r\ng".into(),
            )),
            Modifiers::default(),
        );
        assert_eq!(
            service.with(|editor| editor.value().text.clone()),
            "abcdefg"
        );

        service.handle(
            &Event::Ime(ImeUpdate {
                commit: Some("h\ni".into()),
                ..ImeUpdate::default()
            }),
            Modifiers::default(),
        );
        assert_eq!(
            service.with(|editor| editor.value().text.clone()),
            "abcdefghi"
        );

        service.set_multiline(true);
        service.handle(&Event::Text("\nj".into()), Modifiers::default());
        assert_eq!(
            service.with(|editor| editor.value().text.clone()),
            "abcdefghi\nj"
        );
    }

    #[test]
    fn composition_is_provisional_and_only_the_candidate_commit_enters_history() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&calls);
        let filter: InputFilter = Rc::new(move |proposal| {
            recorded.borrow_mut().push(proposal.after.text.clone());
            if proposal
                .after
                .text
                .chars()
                .all(|character| ('\u{4e00}'..='\u{9fff}').contains(&character))
            {
                EditDecision::Accept
            } else {
                EditDecision::Reject
            }
        });
        let mut editor = TextEditor::new("张三");
        editor.set_selection(TextSelection::new(3, 6));
        editor.set_preedit(Some(Preedit::new("shang", 5)));
        assert_eq!(editor.value.text, "张三");
        assert_eq!(editor.displayed(), ("张shang".into(), Some(3..8), 8));
        assert!(calls.borrow().is_empty());
        assert!(!editor.set_text("张三"));
        assert!(editor.preedit().is_some());
        let outcome = editor.commit("尚", Some(&filter));
        assert!(outcome.committed);
        assert_eq!(editor.value.text, "张尚");
        assert_eq!(&*calls.borrow(), &["张尚"]);
        editor.step_history(false);
        assert_eq!(
            editor.value,
            EditingValue {
                text: "张三".into(),
                selection: TextSelection::new(3, 6)
            }
        );
        editor.set_preedit(Some(Preedit::new("bad", 3)));
        let revision = editor.revision();
        assert!(editor.commit("!", Some(&filter)).rejected);
        assert!(editor.preedit().is_none());
        assert_eq!(editor.revision(), revision + 1);
        assert_eq!(editor.value.text, "张三");
        assert!(editor.undo.is_empty());
        editor.set_preedit(Some(Preedit::new("cancel", 6)));
        editor.set_preedit(None);
        assert_eq!(editor.value.text, "张三");
        assert!(editor.undo.is_empty());
        editor.set_selection(TextSelection::collapsed(6));
        let count = calls.borrow().len();
        let replacement = ImeUpdate {
            delete: Some(SurroundingDelete {
                before: 3,
                after: 0,
            }),
            commit: Some("尚".into()),
            preedit: Some(Preedit::new("next", 4)),
        };
        assert!(editor.apply_ime(&replacement, Some(&filter)).committed);
        assert_eq!(editor.value.text, "张尚");
        assert_eq!(editor.preedit(), replacement.preedit.as_ref());
        assert_eq!(calls.borrow().len(), count + 1);
        editor.step_history(false);
        assert_eq!(editor.value.text, "张三");
        assert!(editor.undo.is_empty());
        assert!(
            editor
                .apply_ime(
                    &ImeUpdate {
                        commit: Some("!".into()),
                        ..replacement
                    },
                    Some(&filter)
                )
                .rejected
        );
        assert_eq!(
            editor.value.text, "张三",
            "rejection rolls back the entire surrounding replacement"
        );
        assert!(editor.undo.is_empty());
        assert!(editor.preedit().is_none());
        let deletion = ImeUpdate {
            delete: Some(SurroundingDelete {
                before: 3,
                after: 0,
            }),
            ..ImeUpdate::default()
        };
        assert!(editor.apply_ime(&deletion, Some(&filter)).committed);
        assert_eq!(editor.value.text, "张");
        assert!(
            editor
                .apply_ime(
                    &ImeUpdate {
                        commit: Some("!".into()),
                        ..ImeUpdate::default()
                    },
                    Some(&filter)
                )
                .rejected
        );
        assert_eq!(
            editor.value.text, "张",
            "independent batches cannot roll back each other"
        );
        editor.step_history(false);
        assert_eq!(editor.value.text, "张三");

        editor.set_text("甲乙丙丁");
        let selected = TextSelection::new(
            crate::TextPosition::new(9, crate::TextAffinity::Upstream),
            3,
        );
        editor.set_selection(selected);
        assert!(
            editor
                .apply_ime(
                    &ImeUpdate {
                        delete: Some(SurroundingDelete {
                            before: 3,
                            after: 3
                        }),
                        ..ImeUpdate::default()
                    },
                    None
                )
                .committed
        );
        assert_eq!(
            editor.value,
            EditingValue {
                text: "乙丙".into(),
                selection: TextSelection::new(
                    crate::TextPosition::new(6, crate::TextAffinity::Upstream),
                    0,
                ),
            },
            "surrounding counts exclude the selected text"
        );
        editor.step_history(false);
        assert_eq!(editor.value.selection, selected);
        editor.set_preedit(Some(Preedit::new("pending", 7)));
        assert!(
            editor
                .apply_ime(
                    &ImeUpdate {
                        delete: Some(SurroundingDelete {
                            before: 3,
                            after: 3
                        }),
                        commit: Some("尚".into()),
                        preedit: None,
                    },
                    None
                )
                .committed
        );
        assert_eq!(editor.value.text, "尚");
        editor.step_history(false);
        assert_eq!(editor.value.text, "甲乙丙丁");

        editor.set_preedit(Some(Preedit::new("pending", 7)));
        let reset = editor.ime_reset_revision();
        assert!(!editor.set_text("甲乙丙丁"));
        assert_eq!(editor.ime_reset_revision(), reset);
        assert!(editor.set_text("甲乙"));
        assert!(editor.preedit().is_none());
        assert_eq!(editor.ime_reset_revision(), reset + 1);
        editor.set_preedit(Some(Preedit::new("next", 4)));
        let reset = editor.ime_reset_revision();
        editor.set_selection(editor.value().selection);
        assert_eq!(editor.ime_reset_revision(), reset + 1);
        assert!(editor.preedit().is_none());

        let rewrite: InputFilter = Rc::new(|proposal| {
            EditDecision::Replace(EditingValue {
                text: format!("{}正", proposal.before.text),
                selection: TextSelection::collapsed(proposal.before.text.len() + 3),
            })
        });
        let reset = editor.ime_reset_revision();
        let update = ImeUpdate {
            commit: Some("错".into()),
            preedit: Some(Preedit::new("next", 4)),
            ..Default::default()
        };
        assert!(editor.apply_ime(&update, Some(&rewrite)).committed);
        assert!(editor.preedit().is_none());
        assert_eq!(editor.ime_reset_revision(), reset + 1);
        let reset = editor.ime_reset_revision();
        assert!(editor.apply_ime(&update, None).committed);
        assert_eq!(editor.ime_reset_revision(), reset);
        assert_eq!(editor.preedit(), update.preedit.as_ref());

        let mut service = Editor::local("甲");
        service.set_multiline(true);
        service.filter = Some(filter);
        let outcome = service
            .handle(&Event::KeyPressed { key: Key::Enter }, Modifiers::default())
            .unwrap();
        assert!(outcome.rejected);
        assert_eq!(service.with(|editor| editor.value().text.clone()), "甲");
        service.update(|editor| editor.set_preedit(Some(Preedit::new("pending", 7))));
        assert!(
            service
                .handle(&Event::KeyPressed { key: Key::Enter }, Modifiers::default())
                .is_none()
        );
        assert!(service.with(|editor| editor.preedit().is_some()));
        let mut editor = TextEditor::new("abc");
        let revision = editor.revision();
        editor.set_selection(
            TextSelection::collapsed(3).with_affinity(crate::TextAffinity::Upstream),
        );
        assert_eq!(editor.revision(), revision + 1);
        assert_eq!(
            editor.value().selection.caret.affinity,
            crate::TextAffinity::Upstream
        );
        editor.commit("x", None);
        editor.step_history(false);
        assert_eq!(
            editor.value().selection.position(),
            crate::TextPosition::new(3, crate::TextAffinity::Upstream)
        );
        let selected = TextSelection::new(
            crate::TextPosition::new(2, crate::TextAffinity::Upstream),
            5,
        );
        editor.set_selection(selected);
        editor.set_text("甲乙");
        let clamped = TextSelection::new(
            crate::TextPosition::new(0, crate::TextAffinity::Upstream),
            3,
        );
        assert_eq!(editor.value.selection, clamped);
        let rewrite: InputFilter = Rc::new(move |_| {
            EditDecision::Replace(EditingValue {
                text: "甲乙".into(),
                selection: selected,
            })
        });
        editor.set_selection(TextSelection::collapsed(0));
        editor.commit("x", Some(&rewrite));
        assert_eq!(editor.value.selection, clamped);
        let revision = editor.revision();
        let mut moved = clamped;
        moved.anchor.affinity = crate::TextAffinity::Downstream;
        assert!(editor.set_selection(moved));
        assert_eq!(editor.revision(), revision + 1);
        let same_byte = TextSelection::new(
            crate::TextPosition::new(3, crate::TextAffinity::Upstream),
            3,
        );
        assert!(same_byte.is_collapsed());
        assert_eq!(same_byte.range(), 3..3);
        service.filter = None;
        service.update(|editor| {
            editor.set_text("abc");
            editor.set_selection(TextSelection::new(
                crate::TextPosition::new(1, crate::TextAffinity::Upstream),
                2,
            ));
        });
        service.handle(
            &Event::KeyPressed { key: Key::Right },
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        assert_eq!(
            service.with(|editor| editor.value.selection),
            TextSelection::new(
                crate::TextPosition::new(1, crate::TextAffinity::Upstream),
                3
            ),
        );
        service.handle(&Event::KeyPressed { key: Key::Left }, Modifiers::default());
        assert_eq!(
            service.with(|editor| editor.value.selection),
            TextSelection::collapsed(crate::TextPosition::new(1, crate::TextAffinity::Upstream)),
        );
        let proposals = Rc::new(RefCell::new(Vec::new()));
        let notifications = Rc::new(RefCell::new(Vec::new()));
        let captured = Rc::clone(&proposals);
        service.filter = Some(Rc::new(move |proposal| {
            captured.borrow_mut().push(proposal.after.text.clone());
            if proposal.after.text.is_empty() {
                EditDecision::Reject
            } else {
                EditDecision::Accept
            }
        }));
        let captured = Rc::clone(&notifications);
        service.on_input = Some(Rc::new(move |text| captured.borrow_mut().push(text)));
        let control = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        service.update(|editor| {
            editor.set_text("hello   world");
            editor.set_selection(TextSelection::collapsed(13));
        });
        service.handle(
            &Event::KeyPressed {
                key: Key::Backspace,
            },
            control,
        );
        assert_eq!(service.with(|editor| editor.value.text.clone()), "hello   ");
        assert_eq!(&*proposals.borrow(), &["hello   "]);
        assert_eq!(&*notifications.borrow(), &["hello   "]);
        service.handle(
            &Event::KeyPressed {
                key: Key::Char('z'),
            },
            control,
        );
        assert_eq!(
            service.with(|editor| editor.value.selection),
            TextSelection::collapsed(13)
        );
        service.update(|editor| editor.set_selection(TextSelection::collapsed(0)));
        service.handle(&Event::KeyPressed { key: Key::Delete }, control);
        assert_eq!(service.with(|editor| editor.value.text.clone()), "   world");
        service.update(|editor| editor.set_selection(TextSelection::new(3, 8)));
        service.handle(
            &Event::KeyPressed {
                key: Key::Backspace,
            },
            control,
        );
        assert_eq!(service.with(|editor| editor.value.text.clone()), "   ");
        let count = notifications.borrow().len();
        service.update(|editor| editor.set_selection(TextSelection::collapsed(0)));
        assert!(
            service
                .handle(&Event::KeyPressed { key: Key::Delete }, control)
                .unwrap()
                .rejected
        );
        assert_eq!(notifications.borrow().len(), count);
        assert_eq!(service.with(|editor| editor.value.text.clone()), "   ");
        for modifiers in [
            Modifiers {
                alt: true,
                ..Default::default()
            },
            Modifiers {
                logo: true,
                ..control
            },
            Modifiers {
                alt: true,
                ..control
            },
        ] {
            for key in [
                Key::Backspace,
                Key::Delete,
                Key::Left,
                Key::Home,
                Key::Char('a'),
                Key::Char('z'),
                Key::Char('y'),
            ] {
                let before = service.with(|editor| (editor.value.clone(), editor.revision()));
                assert!(
                    service
                        .handle(&Event::KeyPressed { key }, modifiers)
                        .is_none()
                );
                assert_eq!(
                    service.with(|editor| (editor.value.clone(), editor.revision())),
                    before
                );
            }
        }
        service.update(|editor| editor.set_preedit(Some(Preedit::new("pending", 7))));
        assert!(
            service
                .handle(
                    &Event::KeyPressed {
                        key: Key::Backspace
                    },
                    control
                )
                .is_none()
        );
        assert!(service.with(|editor| editor.preedit().is_some()));
    }
    #[test]
    fn password_projection_preserves_source_boundaries_and_composition() {
        use crate::input::ime::ContentPurpose;
        let service = Editor::local("a汉e\u{301}👩‍💻\r\nz");
        service.set_multiline(true);
        service.configure_display(ContentPurpose::Password, None);
        let display = service.display();
        assert_eq!(display.text(), "••••\r\n•");
        for (source, rendered) in [(0, 0), (1, 3), (4, 6), (7, 9), (18, 12), (20, 14), (21, 17)] {
            let position = crate::TextPosition::new(source, crate::TextAffinity::Upstream);
            assert_eq!(display.to_display(position).offset, rendered);
            assert_eq!(display.to_source(display.to_display(position)), position);
        }
        assert!(Rc::ptr_eq(&display, &service.display()));
        service.update(|model| {
            model.set_selection(TextSelection::new(1, 7));
            model.set_preedit(Some(Preedit::new("你👩‍💻", 3)));
        });
        let composing = service.display();
        assert_eq!(composing.text(), "••••\r\n•");
        assert_eq!(composing.composition(), Some(3..9));
        assert_eq!(composing.caret().offset, 6);
        assert_eq!(composing.to_source(9.into()).offset, 7);
        assert_eq!(service.committed_display().text(), "••••\r\n•");
        let held = service.with(|model| model.value().clone());
        service.configure_display(ContentPurpose::Password, Some(false));
        assert!(service.sensitive());
        assert!(!service.obscured());
        assert_eq!(service.display().text(), held.text);
        assert_eq!(service.with(|model| model.value().clone()), held);
        assert!(service.with(|model| model.preedit().is_none()));

        let words = Editor::local("left right");
        words.configure_display(ContentPurpose::Password, None);
        words.update(|model| model.set_selection(TextSelection::collapsed(10)));
        words.handle(
            &Event::KeyPressed {
                key: Key::Backspace,
            },
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        assert!(words.with(|model| model.value().text.is_empty()));
        words.configure_display(ContentPurpose::Password, Some(false));
        words.handle(
            &Event::KeyPressed {
                key: Key::Char('z'),
            },
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        assert_eq!(words.with(|model| model.value().text.clone()), "left right");
        assert_eq!(
            words.with(|model| model.value().selection),
            TextSelection::collapsed(10)
        );
    }
}
