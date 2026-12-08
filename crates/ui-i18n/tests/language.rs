//! The language service: auto resolves the system list, and a switch replaces the text.

use ui_core::TranslationSource;
use ui_i18n::{CatalogSource, Language, LanguageChoice, LanguageSource};
use unic_langid::langid;

const EN: &str = "greeting = Hello";
const ZH: &str = "greeting = 你好";

#[test]
fn a_switch_changes_the_text_and_bumps_the_revision() {
    let system = vec!["zh-CN".to_string()];
    let language =
        Language::from_sources(LanguageChoice::Auto, &system, &[("en", EN), ("zh-CN", ZH)])
            .expect("a language");

    assert_eq!(&*language.catalog().text_by_id("greeting"), "你好");

    let source = CatalogSource(language.catalog());
    assert_eq!(source.text("greeting"), "你好");

    assert_eq!(language.resolved(), langid!("zh-CN"));
    assert_eq!(language.revision(), 0);

    language
        .set_choice(LanguageChoice::Fixed(langid!("en")))
        .expect("English is shipped");
    assert_eq!(&*language.catalog().text_by_id("greeting"), "Hello");
    assert_eq!(language.revision(), 1);

    // Asking for a language nothing ships resolves to the fallback rather than failing.
    language
        .set_choice(LanguageChoice::Fixed(langid!("fr")))
        .expect("a catalog still builds");
    assert_eq!(language.resolved(), langid!("en"));
}

#[test]
fn an_app_catalog_is_asked_first_and_the_control_catalog_still_answers() {
    let app = "greeting = Hello from the app";
    let language =
        Language::layered(LanguageChoice::Auto, &[], "en", &[("en", app)]).expect("a language");
    let source = CatalogSource(language.catalog());

    assert_eq!(source.text("greeting"), "Hello from the app");
    // A key the app does not define still reads from the control package's catalog.
    assert_eq!(source.text("language-name"), "English");
}

#[test]
fn a_live_source_follows_a_switch_and_reports_the_revision() {
    let system = vec!["en".to_string()];
    let language =
        Language::from_sources(LanguageChoice::Auto, &system, &[("en", EN), ("zh-CN", ZH)])
            .expect("a language");
    let source = LanguageSource(std::sync::Arc::clone(&language));

    assert_eq!(source.text("greeting"), "Hello");
    assert_eq!(source.revision(), 0);

    source
        .set_languages(Some(&["zh-CN".to_string()]))
        .expect("Chinese is shipped");
    assert_eq!(source.text("greeting"), "你好");
    assert_eq!(source.revision(), 1);

    source
        .set_languages(None)
        .expect("auto resolves through the captured system list");
    assert_eq!(source.text("greeting"), "Hello");
    assert_eq!(source.revision(), 2);
}
