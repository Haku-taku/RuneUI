//! The picker in a dialog window of its own.
//!
//! Run inside a nested session:
//! `cargo run --release -p ui-picker --example picker`.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ui_core::view::{LanguagePreference, MotionPreference, ThemePreference};
use ui_core::{Env, Props};
use ui_host::{AppOptions, Application, Script, WindowId, WindowOptions};
use ui_i18n::{Language, LanguageChoice};
use ui_picker::{FileFilter, MIN_SIZE, PackOf, Picker, PickerOptions, PickerOutcome};
use ui_style::StyleScope;

const APP_ID: &str = "dev.ui.picker";
const SIZE: (u32, u32) = (900, 600);

struct Demo;

impl Application for Demo {
    fn window_closed(
        &mut self,
        _window: WindowId,
        _reason: ui_host::CloseReason,
        _cx: &mut ui_host::AppCx<'_>,
    ) {
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("picker: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let seconds = std::env::var("PICKER_DEMO_SECONDS")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .map(Duration::from_secs_f32);
    let mut options = AppOptions::daemon()
        .with_font(ui_host::FontFace {
            name: "Inter".to_string(),
            data: include_bytes!("../../assets/fonts/InterVariable.ttf")
                .as_slice()
                .into(),
        })
        .with_font(ui_host::FontFace {
            name: "Material Symbols Outlined".to_string(),
            data: include_bytes!("../../assets/fonts/MaterialSymbolsOutlined.ttf")
                .as_slice()
                .into(),
        })
        .with_script(Script {
            duration: seconds,
            ..Script::default()
        });
    for (chord, id) in Picker::shortcuts() {
        options = options.with_shortcut(chord, id);
    }
    let language = Language::builtin(LanguageChoice::Auto, &[])
        .map_err(|error| format!("the builtin catalog did not load: {error}"))?;
    let mut style_props = Props::new();
    style_props.set(ThemePreference::System);
    style_props.set(MotionPreference::System);
    style_props.set(LanguagePreference::System);
    style_props.set(Arc::new(ui_i18n::LanguageSource(Arc::clone(&language)))
        as Arc<dyn ui_core::TranslationSource>);
    options.style_env = Some(Env::with_props(None, (), style_props));
    options.style_resolver = Some(Rc::new(ui_host::CssStyleResolver::new()));
    ui_host::run(options, |cx: &mut ui_host::AppCx<'_>| {
        let parent = cx.open_window(
            WindowOptions::window(APP_ID, "picker parent", (520, 360)),
            |_| ui_host::View::column(),
        );
        let parent = parent.id();
        let listings = cx
            .listings()
            .ok_or_else(|| "this host has no directory listing service".to_string())?;
        let searches = cx
            .searches()
            .ok_or_else(|| "this host has no recursive search service".to_string())?;
        let watches = cx
            .watches()
            .ok_or_else(|| "this host has no directory watch service".to_string())?;
        let start = std::env::var_os("PICKER_DEMO_START")
            .map(PathBuf::from)
            .or_else(|| cx.places().first().map(|place| place.path.clone()))
            .unwrap_or_else(|| PathBuf::from("."));
        let env = language_env(&cx.languages());
        let appearance = StyleScope::of(&env).appearance;
        let pack: PackOf = |_| {
            static PACK: std::sync::OnceLock<ui_style::Style> = std::sync::OnceLock::new();
            PACK.get_or_init(ui_style::legacy_pack)
        };
        let scoped = ui_style::with_scope(Some(Arc::clone(&env)), StyleScope::new(appearance), ());
        let options = PickerOptions::new(listings, start, pack, scoped)
            .filters(vec![
                FileFilter::new("All files", vec!["*".to_string()]),
                FileFilter::new(
                    "Images",
                    vec![
                        "*.png".to_string(),
                        "*.jpg".to_string(),
                        "*.jpeg".to_string(),
                        "*.webp".to_string(),
                    ],
                ),
            ])
            .places(cx.places().to_vec())
            .devices(cx.devices().to_vec())
            .volumes(cx.volumes())
            .thumbnails(cx.thumbnails())
            .file_icons(cx.file_icons())
            .searches(searches)
            .watches(watches);
        let options = match cx.file_operations() {
            Some(operations) => options.file_operations(operations),
            None => options,
        };
        let picker = Picker::new(options, |outcome: PickerOutcome| match outcome {
            PickerOutcome::Selected(selection) => {
                eprintln!("picker: selected {}", selection.paths.len());
            }
            PickerOutcome::Cancelled => eprintln!("picker: cancelled"),
        });
        let opening = cx.open_window(
            WindowOptions::dialog(APP_ID, "Open", SIZE, parent)
                .with_modal(true)
                .with_min_size(MIN_SIZE),
            move |_| picker,
        );
        if let Some(Err(error)) = opening.try_result() {
            return Err(format!("the picker dialog did not open: {error}").into());
        }
        Ok(Demo)
    })
    .map_err(|error| error.to_string())
}

fn language_env(system: &[String]) -> Arc<Env> {
    let mut props = Props::new();
    props.set(MotionPreference::System);
    match Language::builtin(LanguageChoice::Auto, system) {
        Ok(language) => Env::with_props(Some(Env::root()), language, props),
        Err(_) => Env::with_props(Some(Env::root()), (), props),
    }
}
