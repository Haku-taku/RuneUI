//! Input-method composition kept separate from committed application text.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurroundingDelete {
    pub before: usize,
    pub after: usize,
}

/// One mounted editor session, independent of the native surface and frame number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextSessionId(u64);

impl TextSessionId {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Default for TextSessionId {
    fn default() -> Self {
        Self::new()
    }
}

/// Native text carries the session published when its producer accepted the input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextInput {
    Text(String),
    Ime(ImeUpdate),
}

impl TextInput {
    /// Keep native ownership even when no editor was enabled at the producer.
    pub fn event(self, session: Option<TextSessionId>) -> crate::Event {
        crate::Event::TextInput {
            session,
            input: self,
        }
    }

    /// Synthetic input and the retiring application loop use the unscoped form.
    pub fn into_event(self) -> crate::Event {
        match self {
            Self::Text(text) => crate::Event::Text(text),
            Self::Ime(update) => crate::Event::Ime(update),
        }
    }
}

/// One complete native transaction; `preedit` is its final composition snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeUpdate {
    pub delete: Option<SurroundingDelete>,
    pub commit: Option<String>,
    pub preedit: Option<Preedit>,
}

/// What an input is for, as an input method needs to know it.
///
/// Native backends map unsupported hints to their ordinary text fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContentPurpose {
    /// Free text, the default.
    #[default]
    Normal,
    /// A number: the input method may offer digits and a sign.
    Number,
    /// A time of day: the input method may offer its own time entry.
    Time,
    Alpha,
    Digits,
    Phone,
    Url,
    Email,
    Name,
    Password,
    Pin,
    Date,
    DateTime,
    Terminal,
    Search,
}

impl ContentPurpose {
    pub fn sensitive(self) -> bool {
        matches!(self, Self::Password | Self::Pin)
    }
}

/// The string an input method is composing, and where its own caret sits inside it.
///
/// The app's buffer stays committed-only: this is engine state, drawn after the caret and
/// reported to the compositor as the cursor position, never merged until it commits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    /// Bytes being composed, in the order the input method gave them.
    pub text: String,
    /// The input method's caret inside `text`, in bytes.
    pub cursor: usize,
}

impl Preedit {
    pub fn new(text: impl Into<String>, cursor: usize) -> Self {
        Self {
            text: text.into(),
            cursor,
        }
    }

    /// Nothing is being composed.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}
