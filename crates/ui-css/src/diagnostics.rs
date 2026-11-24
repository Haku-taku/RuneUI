//! Source positions and the problems a parse reports.
//!
//! The byte span is what a procedural macro needs to point its own tokens at the
//! offending text; line and column are what a person reads in the terminal.

use core::fmt;

/// A byte range in the parsed source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// An empty span at `byte`.
    pub const fn at(byte: usize) -> Self {
        Self {
            start: byte,
            end: byte,
        }
    }
}

/// One problem: what went wrong and where the author can find it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
    /// One-based line number.
    pub line: u32,
    /// One-based column, in UTF-16 code units as editors count them.
    pub column: u32,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

/// Every problem one parse found, in source order.
///
/// A strict parse stops at the first problem; a permissive one keeps going and
/// reports the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    pub items: Vec<Diagnostic>,
}

impl Diagnostics {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn first(&self) -> Option<&Diagnostic> {
        self.items.first()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items.iter()
    }

    /// Record a problem at a one-based source location.
    pub fn push(&mut self, message: impl Into<String>, span: Span, line: u32, column: u32) {
        self.items.push(Diagnostic {
            message: message.into(),
            span,
            line,
            column,
        });
    }
}

impl fmt::Display for Diagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, diagnostic) in self.items.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{diagnostic}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Diagnostics {}
