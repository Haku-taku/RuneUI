//! Fluent-backed catalogs for the workspace's built-in strings.
//!
//! The build script turns `locales/en/**/*.ftl` into `Msg` constants, so a missing key is a
//! compile error. No-argument messages are formatted once per locale and indexed by `Msg`.

mod args;
mod catalog;
mod language;
mod number;

use std::sync::Arc;
use ui_core::TranslationSource;

include!(concat!(env!("OUT_DIR"), "/msg.rs"));

pub use args::{Args, IntoArg, Value};
pub use catalog::{Catalog, LoadError};
pub use language::{Language, LanguageChoice, language_names};
pub use unic_langid::LanguageIdentifier;

/// Adapt a Fluent catalog to the engine's translation boundary.
pub struct CatalogSource(pub Arc<Catalog>);

impl TranslationSource for CatalogSource {
    fn text(&self, id: &str) -> String {
        self.0.text_by_id(id).to_string()
    }

    fn text_with(&self, id: &str, args: &[(&str, ui_core::TranslationArg<'_>)]) -> String {
        let mut bag = Args::new();
        for (name, value) in args {
            match value {
                ui_core::TranslationArg::Str(value) => bag.set(name, *value),
                ui_core::TranslationArg::Number(value) => bag.set(name, *value),
            }
        }
        self.0.text_by_id_with(id, &bag).to_string()
    }
}

/// A live catalog: reads always resolve against the language's current choice.
///
/// Unlike [`CatalogSource`], which snapshots one catalog, this source keeps the
/// [`Language`] object so a host can switch languages without rebuilding the
/// style environment.
pub struct LanguageSource(pub Arc<Language>);

impl LanguageSource {
    fn text_with_args(&self, id: &str, args: &[(&str, ui_core::TranslationArg<'_>)]) -> String {
        let mut bag = Args::new();
        for (name, value) in args {
            match value {
                ui_core::TranslationArg::Str(value) => bag.set(name, *value),
                ui_core::TranslationArg::Number(value) => bag.set(name, *value),
            }
        }
        self.0.catalog().text_by_id_with(id, &bag).to_string()
    }
}

impl TranslationSource for LanguageSource {
    fn text(&self, id: &str) -> String {
        self.0.catalog().text_by_id(id).to_string()
    }

    fn text_with(&self, id: &str, args: &[(&str, ui_core::TranslationArg<'_>)]) -> String {
        self.text_with_args(id, args)
    }

    fn revision(&self) -> u64 {
        self.0.revision()
    }

    fn set_languages(&self, fixed: Option<&[String]>) -> Result<(), String> {
        let choice = match fixed.and_then(|tags| tags.first()) {
            Some(tag) => tag
                .parse()
                .map(LanguageChoice::Fixed)
                .map_err(|_| format!("not a language tag: {tag}"))?,
            None => LanguageChoice::Auto,
        };
        self.0.set_choice(choice).map_err(|error| error.to_string())
    }
}
