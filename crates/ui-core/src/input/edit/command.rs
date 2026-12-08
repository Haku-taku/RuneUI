//! Semantic editing commands and their configurable keyboard mapping.

use crate::{Key, KeyChord, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextMovement {
    Character { forward: bool },
    Word { forward: bool },
    Line { forward: bool },
    Page { forward: bool },
    LineEdge { end: bool },
    DocumentEdge { end: bool },
}

/// Ownership is independent of whether executing the command changes the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorCommand {
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
    SelectAll,
    Delete {
        backwards: bool,
        word: bool,
    },
    Move {
        movement: TextMovement,
        extend: bool,
    },
    InsertNewline,
    InsertTab,
    /// Leave editor navigation through the ordinary focus policy.
    MoveFocus {
        forward: bool,
    },
    /// The platform will deliver text separately from the physical key.
    AwaitText,
    /// The input method retains the key; no editing default executes.
    Composition,
    /// Equally specific configured bindings disagree; no action may execute.
    Ambiguous,
}

/// A per-editor mapping. Control defaults serve the current Linux and Windows hosts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorKeymap {
    bindings: Vec<(KeyChord, EditorCommand)>,
}

impl Default for EditorKeymap {
    fn default() -> Self {
        Self::with_primary(Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        })
    }
}

impl EditorKeymap {
    /// Opt into literal Tab insertion with Control+Tab as the focus exit.
    /// Shift+Tab keeps the default reverse traversal.
    pub fn with_tab_insertion(mut self) -> Self {
        self.rebind(
            EditorCommand::InsertTab,
            KeyChord::new(Key::Tab, Modifiers::NONE),
        );
        for forward in [true, false] {
            self.rebind(
                EditorCommand::MoveFocus { forward },
                KeyChord::new(
                    Key::Tab,
                    Modifiers {
                        ctrl: true,
                        shift: !forward,
                        ..Modifiers::NONE
                    },
                ),
            );
        }
        self
    }

    /// Select the primary command modifier explicitly; no target checks are needed.
    pub fn with_primary(primary: Modifiers) -> Self {
        let mut bindings = Vec::new();
        for (key, command) in [
            ('c', EditorCommand::Copy),
            ('x', EditorCommand::Cut),
            ('v', EditorCommand::Paste),
            ('z', EditorCommand::Undo),
            ('y', EditorCommand::Redo),
            ('a', EditorCommand::SelectAll),
        ] {
            bindings.push((KeyChord::new(Key::Char(key), primary), command));
        }
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        bindings.push((
            KeyChord::new(Key::Char('z'), primary.union(shift)),
            EditorCommand::Redo,
        ));
        bindings.push((KeyChord::new(Key::Insert, shift), EditorCommand::Paste));
        bindings.push((
            KeyChord::new(Key::Char('v'), primary.union(shift)),
            EditorCommand::Paste,
        ));
        for extend in [false, true] {
            let modifiers = if extend { shift } else { Modifiers::NONE };
            for (key, forward) in [(Key::Left, false), (Key::Right, true)] {
                bindings.push((
                    KeyChord::new(key, modifiers),
                    EditorCommand::Move {
                        movement: TextMovement::Character { forward },
                        extend,
                    },
                ));
                bindings.push((
                    KeyChord::new(key, modifiers.union(primary)),
                    EditorCommand::Move {
                        movement: TextMovement::Word { forward },
                        extend,
                    },
                ));
            }
            for (key, movement) in [
                (Key::Up, TextMovement::Line { forward: false }),
                (Key::Down, TextMovement::Line { forward: true }),
                (Key::PageUp, TextMovement::Page { forward: false }),
                (Key::PageDown, TextMovement::Page { forward: true }),
                (Key::Home, TextMovement::LineEdge { end: false }),
                (Key::End, TextMovement::LineEdge { end: true }),
            ] {
                bindings.push((
                    KeyChord::new(key, modifiers),
                    EditorCommand::Move { movement, extend },
                ));
            }
            for (key, end) in [(Key::Home, false), (Key::End, true)] {
                bindings.push((
                    KeyChord::new(key, modifiers.union(primary)),
                    EditorCommand::Move {
                        movement: TextMovement::DocumentEdge { end },
                        extend,
                    },
                ));
            }
            bindings.push((
                KeyChord::new(Key::Enter, modifiers),
                EditorCommand::InsertNewline,
            ));
            for (key, backwards) in [(Key::Backspace, true), (Key::Delete, false)] {
                bindings.push((
                    KeyChord::new(key, modifiers),
                    EditorCommand::Delete {
                        backwards,
                        word: false,
                    },
                ));
                bindings.push((
                    KeyChord::new(key, modifiers.union(primary)),
                    EditorCommand::Delete {
                        backwards,
                        word: true,
                    },
                ));
            }
        }
        Self { bindings }
    }

    /// Replace every spelling of a command. The old chords become available to outer scopes.
    pub fn rebind(&mut self, command: EditorCommand, chord: KeyChord) {
        self.unbind(command);
        self.bindings.push((chord, command));
    }

    pub fn unbind(&mut self, command: EditorCommand) {
        self.bindings.retain(|(_, previous)| *previous != command);
    }

    pub fn chord_of(&self, command: EditorCommand) -> Option<KeyChord> {
        self.bindings
            .iter()
            .find(|(_, candidate)| *candidate == command)
            .map(|(chord, _)| *chord)
    }

    pub(super) fn resolve(&self, key: Key, modifiers: Modifiers) -> Option<EditorCommand> {
        let mut best = None;
        for (chord, command) in &self.bindings {
            if !chord.matches(key, modifiers) {
                continue;
            }
            match best {
                None => best = Some((chord.freedom(), *command)),
                Some((freedom, _)) if chord.freedom() < freedom => {
                    best = Some((chord.freedom(), *command))
                }
                Some((freedom, previous)) if chord.freedom() == freedom && previous != *command => {
                    best = Some((freedom, EditorCommand::Ambiguous));
                }
                _ => {}
            }
        }
        best.map(|(_, command)| command)
    }
}
