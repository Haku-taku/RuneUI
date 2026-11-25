//! The user's language choice, and the catalog it resolves to.
//!
//! A `Catalog` is one answer for one language. This module holds the question: the
//! application's choice, the platform's language list, and the catalog the two
//! resolve to. It is the object a window keeps so that a later choice reaches it.

use std::fmt;
use std::sync::{Arc, RwLock};

use unic_langid::langid;

use crate::LanguageIdentifier;
use crate::catalog::{Catalog, LoadError};

/// How an application picks its language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguageChoice {
    /// Follow the platform's preferred languages.
    Auto,
    /// Show this language, whatever the platform prefers.
    Fixed(LanguageIdentifier),
}

impl LanguageChoice {
    /// Read `auto` or a BCP-47 tag, as the config file and `--lang` spell them.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text == "auto" {
            return Ok(Self::Auto);
        }
        text.parse()
            .map(Self::Fixed)
            .map_err(|_| format!("not a language tag: {text}"))
    }
}

impl fmt::Display for LanguageChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => formatter.write_str("auto"),
            Self::Fixed(locale) => write!(formatter, "{locale}"),
        }
    }
}

/// The language an application shows, and the catalog that holds its text.
///
/// The catalog is rebuilt when the choice changes, so a window that keeps this
/// object follows a switch on its next build without rebuilding its `Env`.
pub struct Language {
    /// The app's own locales first, the control package's underneath.
    tiers: Vec<Tier>,
    /// The platform's answer, in the order it gave it.
    system: Vec<String>,
    state: RwLock<State>,
}

/// One origin's FTL sources: an application's own, or the control package's.
struct Tier {
    fallback: LanguageIdentifier,
    sources: Vec<(String, String)>,
}

struct State {
    choice: LanguageChoice,
    catalog: Arc<Catalog>,
    revision: u64,
}

impl Language {
    /// Build from the locales embedded in `ui-i18n`.
    pub fn builtin(choice: LanguageChoice, system: &[String]) -> Result<Arc<Language>, LoadError> {
        Self::from_tiers(choice, system, vec![builtin_tier()])
    }

    /// Build from the application's own FTL sources, keyed by locale tag.
    ///
    /// The tags are the languages the application ships; a choice that names any
    /// other language resolves to the fallback.
    pub fn from_sources(
        choice: LanguageChoice,
        system: &[String],
        sources: &[(&str, &str)],
    ) -> Result<Arc<Language>, LoadError> {
        let tier = Tier {
            fallback: langid!("en"),
            sources: owned_sources(sources),
        };
        Self::from_tiers(choice, system, vec![tier])
    }

    /// Build the application's own catalog over the control package's.
    ///
    /// Both tiers negotiate the choice on their own, so each may land on a different
    /// language; a lookup walks the app's chain first and the control tier answers only
    /// the keys the app does not define. `app_fallback` is the app's source language,
    /// used when the platform's preference names a language the app does not ship.
    pub fn layered(
        choice: LanguageChoice,
        system: &[String],
        app_fallback: &str,
        app_sources: &[(&str, &str)],
    ) -> Result<Arc<Language>, LoadError> {
        if app_sources.is_empty() {
            return Self::builtin(choice, system);
        }
        let fallback: LanguageIdentifier = app_fallback
            .parse()
            .map_err(|_| LoadError::BadLocale(app_fallback.to_string()))?;
        let app = Tier {
            fallback,
            sources: owned_sources(app_sources),
        };
        Self::from_tiers(choice, system, vec![app, builtin_tier()])
    }

    fn from_tiers(
        choice: LanguageChoice,
        system: &[String],
        tiers: Vec<Tier>,
    ) -> Result<Arc<Language>, LoadError> {
        let catalog = Arc::new(resolve_tiers(&choice, system, &tiers)?);
        Ok(Arc::new(Self {
            tiers,
            system: system.to_vec(),
            state: RwLock::new(State {
                choice,
                catalog,
                revision: 0,
            }),
        }))
    }

    /// The choice in force.
    pub fn choice(&self) -> LanguageChoice {
        self.read().choice.clone()
    }

    /// The catalog for that choice.
    pub fn catalog(&self) -> Arc<Catalog> {
        Arc::clone(&self.read().catalog)
    }

    /// The language the catalog holds, after negotiation.
    pub fn resolved(&self) -> LanguageIdentifier {
        self.read().catalog.locale().clone()
    }

    /// Moves whenever the catalog is replaced, so a host can tell a switch happened.
    pub fn revision(&self) -> u64 {
        self.read().revision
    }

    /// Show a different language. The catalog is replaced on success; on failure the
    /// old one stays and the error says why the new one could not be built.
    pub fn set_choice(&self, choice: LanguageChoice) -> Result<(), LoadError> {
        let catalog = Arc::new(resolve_tiers(&choice, &self.system, &self.tiers)?);
        let mut state = self.write();
        state.choice = choice;
        state.catalog = catalog;
        state.revision += 1;
        Ok(())
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        match self.state.read() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        match self.state.write() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn builtin_tier() -> Tier {
    let sources = crate::LOCALES
        .iter()
        .map(|files| (files.tag.to_string(), files.source.to_string()))
        .collect();
    Tier {
        fallback: langid!("en"),
        sources,
    }
}

fn owned_sources(sources: &[(&str, &str)]) -> Vec<(String, String)> {
    sources
        .iter()
        .map(|(tag, source)| ((*tag).to_string(), (*source).to_string()))
        .collect()
}

/// Resolve each tier and chain the catalogs, the first tier answering first.
fn resolve_tiers(
    choice: &LanguageChoice,
    system: &[String],
    tiers: &[Tier],
) -> Result<Catalog, LoadError> {
    let mut tiers = tiers.iter();
    let Some(first) = tiers.next() else {
        return Err(LoadError::NoLocales(String::new()));
    };
    let mut catalog = resolve(choice, system, &first.fallback, &first.sources)?;
    for tier in tiers {
        catalog = catalog.chain_with(resolve(choice, system, &tier.fallback, &tier.sources)?);
    }
    Ok(catalog)
}

/// Negotiate `choice` against the shipped sources.
fn resolve(
    choice: &LanguageChoice,
    system: &[String],
    fallback: &LanguageIdentifier,
    sources: &[(String, String)],
) -> Result<Catalog, LoadError> {
    let mut preferences: Vec<LanguageIdentifier> = match choice {
        LanguageChoice::Auto => system.iter().filter_map(|tag| tag.parse().ok()).collect(),
        LanguageChoice::Fixed(locale) => vec![locale.clone()],
    };
    // The chain ends in English whether or not the application asked for it: a key
    // the chosen language does not translate must still read as words.
    preferences.push(fallback.clone());
    let sources: Vec<(&str, &str)> = sources
        .iter()
        .map(|(tag, source)| (tag.as_str(), source.as_str()))
        .collect();
    Catalog::from_sources(&preferences, fallback, &sources)
}

/// The endonym of every shipped language, most natural for a picker.
///
/// A locale without a `language-name` message fails the build, so this is as complete
/// as `LOCALES`.
pub fn language_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    crate::LANGUAGE_NAMES.iter().copied()
}
