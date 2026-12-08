//! Input events, kept as plain data so every backend can produce them.

use crate::foundation::geom::Point;

/// Which pointer button an event refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

/// Keys the framework names itself; text input arrives as `Text`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Escape,
    Enter,
    /// Space: arms a focused control until its matching release.
    Space,
    Tab,
    Backspace,
    /// Forward delete: removes the character after the caret.
    Delete,
    /// Insert: overtype in an editor that has it, and a free key for an app's own command.
    Insert,
    Home,
    End,
    /// Page Up: a screenful towards the start of a list or document.
    PageUp,
    /// Page Down: a screenful towards the end.
    PageDown,
    Left,
    Right,
    Up,
    Down,
    /// Print Screen: the screenshot key, which never types text.
    Print,
    /// The context-menu key, and Shift+F10 on keyboards without one.
    Menu,
    /// A function key, 1 through 24.
    Function(u8),
    /// A character pressed with a command modifier (Ctrl/Alt/Logo), so it is a command and
    /// not text: the platform sends it here instead of `Text`, and nothing gets inserted.
    Char(char),
}

/// Held modifier keys, reported whenever the set changes.
///
/// Ambient rather than per-key: a key press does not say which modifiers were down,
/// because the platform reports them separately and a client may miss either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Modifiers {
    /// Nothing held, for a chord that must match a bare key.
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        logo: false,
    };

    /// No modifier held.
    pub fn is_empty(&self) -> bool {
        !(self.shift || self.ctrl || self.alt || self.logo)
    }

    /// The set as a bit per modifier: `shift`, `ctrl`, `alt`, `logo` in that order.
    ///
    /// A chord that leaves a modifier free needs set arithmetic, which four booleans
    /// cannot state.
    pub const fn bits(&self) -> u8 {
        self.shift as u8 | (self.ctrl as u8) << 1 | (self.alt as u8) << 2 | (self.logo as u8) << 3
    }

    /// Every modifier held by either set.
    pub const fn union(self, other: Self) -> Self {
        Self {
            shift: self.shift || other.shift,
            ctrl: self.ctrl || other.ctrl,
            alt: self.alt || other.alt,
            logo: self.logo || other.logo,
        }
    }
}

/// One input event.
///
/// Positions are logical units, the same space as layout, so hit testing needs no conversion.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Native keyboard focus changed, independently of the logical focus owner.
    Focused(bool),
    /// Semantic invocation dispatched through Router::activate after target validation.
    Activate,
    /// Native capture ended without completing the pointer gesture.
    PointerCancelled,
    PointerMoved {
        pos: Point,
    },
    /// The pointer left the surface; nothing is hovered afterwards.
    PointerLeft,
    PointerPressed {
        pos: Point,
        button: PointerButton,
    },
    PointerReleased {
        pos: Point,
        button: PointerButton,
    },
    /// A committed character or string, already decoded by the platform.
    Text(String),
    Ime(crate::input::ime::ImeUpdate),
    /// A native producer's text, addressed to the editor session it served.
    TextInput {
        session: Option<crate::input::ime::TextSessionId>,
        input: crate::input::ime::TextInput,
    },
    /// Clipboard content the platform read for a paste request.
    ///
    /// Separate from `Text`: a paste replaces the selection as one edit, and an app that
    /// filters typed characters must not filter it the same way. A text field takes the
    /// text variant and ignores the others; a file manager takes
    /// [`crate::input::clipboard::ClipboardContent::Files`].
    Paste(crate::input::clipboard::ClipboardContent),
    ClipboardRead {
        request: crate::input::clipboard::ClipboardRequestId,
        result: Result<Option<String>, crate::input::clipboard::ClipboardReadError>,
    },
    KeyPressed {
        key: Key,
    },
    /// A native repeat; one-shot controls retain ownership without activating again.
    KeyRepeated {
        key: Key,
    },
    KeyReleased {
        key: Key,
    },
    /// A wheel or trackpad step, in pixels per axis; a plain wheel reports `y` only.
    Scroll {
        pos: Point,
        delta: Point,
        input: crate::input::scroll::ScrollInput,
    },
    /// The set of held modifiers changed.
    Modifiers(Modifiers),
    /// The input method's composition changed; `None` ends it without committing.
    Preedit(Option<crate::input::ime::Preedit>),
    /// The input method asks for the bytes before and after the caret to be removed.
    DeleteSurrounding {
        before: usize,
        after: usize,
    },
    /// A drag crossing the surface, as the operating system reports it.
    Dnd(crate::input::dnd::DndEvent),
}

impl Event {
    /// A vertical wheel step, the shape every plain mouse reports.
    pub fn wheel(pos: Point, dy: f32) -> Self {
        Event::Scroll {
            pos,
            delta: Point::new(0.0, dy),
            input: crate::input::scroll::ScrollInput {
                source: crate::input::scroll::ScrollSource::Wheel,
                precision: crate::input::scroll::ScrollPrecision::Discrete,
                ..Default::default()
            },
        }
    }

    /// Pointer position this event carries, if any.
    pub fn pos(&self) -> Option<Point> {
        match self {
            Event::PointerMoved { pos }
            | Event::PointerPressed { pos, .. }
            | Event::PointerReleased { pos, .. }
            | Event::Scroll { pos, .. } => Some(*pos),
            Event::Dnd(
                crate::input::dnd::DndEvent::Entered { pos, .. }
                | crate::input::dnd::DndEvent::Over { pos }
                | crate::input::dnd::DndEvent::Dropped { pos, .. },
            ) => Some(*pos),
            Event::PointerLeft | Event::Text(_) | Event::KeyPressed { .. } | Event::Dnd(_) => None,
            Event::KeyRepeated { .. }
            | Event::KeyReleased { .. }
            | Event::Modifiers(_)
            | Event::Activate
            | Event::Focused(_)
            | Event::PointerCancelled => None,
            Event::TextInput { .. }
            | Event::Ime(_)
            | Event::Preedit(_)
            | Event::DeleteSurrounding { .. }
            | Event::Paste(_)
            | Event::ClipboardRead { .. } => None,
        }
    }

    /// True for a pure position report, eligible for ordered movement sampling.
    ///
    /// A wheel is not one of these: it changes a scroller's offset, so the frame has to be
    /// rebuilt. Only a move that cannot change a pixel may be skipped.
    pub fn is_continuous(&self) -> bool {
        matches!(self, Event::PointerMoved { .. })
    }

    /// True when this event can change what is hovered.
    pub fn moves_pointer(&self) -> bool {
        matches!(
            self,
            Event::PointerMoved { .. } | Event::PointerLeft | Event::PointerPressed { .. }
        )
    }
}

/// The input that invoked a control's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivationOrigin {
    Pointer,
    Keyboard,
    Semantic,
}

/// A frozen invocation context; it never borrows the dispatch stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activation {
    pub origin: ActivationOrigin,
    pub modifiers: Modifiers,
}

/// A retained numeric range independent of a control's styling role.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SemanticRange {
    pub minimum: f64,
    pub maximum: f64,
    /// Absence denotes an unknown value, rather than zero progress.
    pub value: Option<f64>,
}

/// The direction of a control, independent of its visual styling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticOrientation {
    Horizontal,
    Vertical,
}

/// Neutral control facts; CSS roles never determine these values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Semantics {
    pub name: Option<String>,
    /// Structural heading depth, starting at one.
    pub heading_level: Option<u32>,
    pub labelled_by: Option<Vec<crate::ElementRef>>,
    pub described_by: Option<Vec<crate::ElementRef>>,
    pub required: Option<bool>,
    pub invalid: Option<bool>,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub mixed: Option<bool>,
    pub pressed: Option<bool>,
    pub expanded: Option<bool>,
    /// The role of a popup this control can open.
    pub has_popup: Option<crate::view::Role>,
    pub read_only: Option<bool>,
    pub controls: Option<crate::ElementRef>,
    pub active_descendant: Option<crate::ElementRef>,
    /// One-based logical position, including virtual items that are not mounted.
    pub position_in_set: Option<usize>,
    /// Logical collection size, independent of its mounted working set.
    pub set_size: Option<usize>,
    pub range: Option<SemanticRange>,
    pub orientation: Option<SemanticOrientation>,
}

impl Semantics {
    pub(crate) fn overlay(&mut self, upper: &Self) {
        macro_rules! overlay {
            ($($field:ident),*) => {$(
                if upper.$field.is_some() { self.$field = upper.$field.clone(); }
            )*};
        }
        overlay!(
            name,
            heading_level,
            required,
            invalid,
            checked,
            selected,
            mixed,
            pressed,
            expanded,
            has_popup,
            read_only,
            controls,
            active_descendant,
            position_in_set,
            set_size,
            range,
            orientation
        );
        if let Some(labels) = &upper.labelled_by {
            self.labelled_by = Some(Self::unique_references(labels.iter().cloned()));
        }
        if let Some(descriptions) = &upper.described_by {
            self.described_by = Some(Self::unique_references(descriptions.iter().cloned()));
        }
    }

    fn unique_references(
        references: impl IntoIterator<Item = crate::ElementRef>,
    ) -> Vec<crate::ElementRef> {
        let mut unique = Vec::new();
        for reference in references {
            if !unique.contains(&reference) {
                unique.push(reference);
            }
        }
        unique
    }
}

/// Focused activation policy, independent of the styling role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivationKeys {
    pub shortcut: crate::input::shortcut::ShortcutId,
    pub space: bool,
    pub enter: bool,
}
