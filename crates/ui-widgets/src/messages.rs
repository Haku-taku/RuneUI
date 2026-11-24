//! The narrow message interface controls consume.
//!
//! Controls name this trait and a message id, never a catalog or a locale.
//! `ui-i18n` supplies the implementation; the app installs one as a context
//! property, and the existing `Language` parameter keeps working as a fallback.

use std::sync::Arc;

use ui_i18n::{Args, Catalog, Msg};

/// Text and dates for the built-in messages, in one locale chain.
pub trait Messages: Send + Sync {
    /// A message with no arguments: one array index and one refcount bump.
    fn text(&self, msg: Msg) -> Arc<str>;

    /// The same with arguments, formatted on demand.
    fn text_with(&self, msg: Msg, args: &Args<'_>) -> Arc<str>;

    /// A civil date at CLDR's medium length.
    fn date(&self, year: i32, month: u8, day: u8) -> Option<Arc<str>>;
}

impl Messages for Catalog {
    fn text(&self, msg: Msg) -> Arc<str> {
        Catalog::text(self, msg)
    }

    fn text_with(&self, msg: Msg, args: &Args<'_>) -> Arc<str> {
        Catalog::text_with(self, msg, args)
    }

    fn date(&self, year: i32, month: u8, day: u8) -> Option<Arc<str>> {
        Catalog::date(self, year, month, day)
    }
}
