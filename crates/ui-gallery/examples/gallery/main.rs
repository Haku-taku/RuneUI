//! Acceptance gallery: one window, a nav tree on the left, three styles per section.

mod app;
mod pages;
mod probe;
mod selftest;
mod shell;
mod wallpaper;

use std::path::PathBuf;
use std::time::Duration;

use ui_core::shortcut::ShortcutId;
use ui_host::{
    AppOptions, FontFace, LanguagePolicy, RendererOptions, Script, ThemePolicy,
    WindowOptions,
};

use crate::app::Gallery;
use crate::shell::*;

/// `GALLERY_SECONDS=n`: how long the process runs; five minutes unless set, so an unattended
/// screenshot session cannot outlive the desktop it was started on.
pub(crate) fn lifetime_secs() -> f32 {
    std::env::var("GALLERY_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300.0)
}

/// `GALLERY_SS=n` renders the scene at n× and box-averages down on present.
pub(crate) fn supersample() -> u32 {
    std::env::var("GALLERY_SS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .clamp(1, 4)
}

/// `GALLERY_DARK=0|1` pins the scheme; unset follows the desktop.
fn theme_policy() -> ThemePolicy {
    match std::env::var("GALLERY_DARK").ok().as_deref() {
        Some("0") => ThemePolicy::Light,
        Some("1") => ThemePolicy::Dark,
        _ => ThemePolicy::FollowSystem,
    }
}

/// The words and chords of the engine's built-in text rows, in the app's own language.
fn text_menu_labels(
    chord: impl Fn(ShortcutId) -> Option<ui_core::KeyChord>,
) -> Option<ui_widgets::TextMenuLabels> {
    let catalog = base_env()
        .find::<std::sync::Arc<ui_i18n::Language>>()?
        .catalog();
    let row = |msg: Msg, id: ShortcutId| ui_widgets::MenuRowText {
        label: catalog.text(msg).to_string(),
        shortcut: chord(id).map(|chord| ui_widgets::shortcut_label_in(&*catalog, &chord)),
    };
    Some(ui_widgets::TextMenuLabels {
        select_all: row(
            Msg::WIDGETS_MENU_SELECT_ALL,
            ui_core::ShortcutId::SELECT_ALL,
        ),
        copy: row(Msg::WIDGETS_MENU_COPY, ui_core::ShortcutId::COPY),
        cut: row(Msg::WIDGETS_MENU_CUT, ui_core::ShortcutId::CUT),
        paste: row(Msg::WIDGETS_MENU_PASTE, ui_core::ShortcutId::PASTE),
    })
}

fn face(name: &str, data: &[u8]) -> FontFace {
    FontFace {
        name: name.to_string(),
        data: data.into(),
    }
}

/// `GALLERY_DUMP=1` writes the first drawn frame where the runner's script can name it.
fn dump_path() -> Option<PathBuf> {
    std::env::var_os("GALLERY_DUMP")
        .map(|_| std::env::temp_dir().join("gallery_frame.ppm"))
}

fn script() -> Script {
    Script {
        duration: Some(Duration::from_secs_f32(lifetime_secs())),
        close_after: std::env::var("GALLERY_CLOSE_AFTER")
            .ok()
            .and_then(|s| s.parse::<f32>().ok())
            .map(Duration::from_secs_f32),
        dump: dump_path(),
        heartbeat: std::env::var_os("GALLERY_HEARTBEAT").is_some(),
        ..Script::default()
    }
}

// Run: `WAYLAND_DISPLAY=wayland-2 cargo run -q -p ui-gallery --example gallery`
#[cfg_attr(feature = "profile", hotpath::main)]
fn main() {
    if std::env::var_os("EXITDBG").is_some() {
        ui_host::allow_debugger();
    }
    // A scripted probe drives the engine directly; its knobs ask for that lane.
    if probe::wanted() {
        probe::run();
        return;
    }
    let renderer = RendererOptions {
        uncapped: std::env::var_os("GALLERY_UNCAPPED").is_some(),
        cpu_presenter: std::env::var_os("GALLERY_CPU").is_some(),
        supersample: supersample(),
    };
    if renderer.uncapped {
        eprintln!("[uncapped] frame pacing disabled: fps is throughput, not refresh");
    }
    let options = AppOptions::new(WindowOptions::window(
        "dev.crabsnap.ui.gallery",
        "crabsnap-ui   gallery",
        (WIN_W, WIN_H),
    ))
    // The engine ships no fonts: the host supplies the SF Symbols file the iOS controls use.
    .with_font(face(
        ui_widgets::SF_SYMBOLS_FAMILY,
        include_bytes!("../../../assets/fonts/SFSymbols.ttf"),
    ))
    // Latin text: Inter is the closest open face to SF Pro, so the stack does not fall to
    // whichever sans the host happens to default to.
    .with_font(face(
        TEXT_FAMILY,
        include_bytes!("../../../assets/fonts/InterVariable.ttf"),
    ))
    // WinUI draws its control glyphs from an icon face of its own; the Fluent controls
    // ask for it by the family they registered here.
    .with_font(face(
        ui_widgets_fluent::glyphs::ICON_FAMILY,
        include_bytes!("../../../assets/fonts/FluentSystemIcons-Regular.ttf"),
    ))
    .with_stack(TEXT_STACK.iter().copied())
    .with_theme(theme_policy())
    .with_languages(LanguagePolicy::System)
    .with_renderer(renderer)
    .with_script(script());
    let mut options = options;
    // The photo the whole shell sits on; without it the surface colour is the letterbox.
    if let Some(photo) = wallpaper::entry() {
        options.images.push(photo);
    }
    let result = ui_host::run(options, |ctx| {
        // The catalog scope must be published before the menu labels are formed.
        let gallery = Gallery::new(ctx.languages(), ctx.theme());
        let labels = text_menu_labels(|id| ctx.chord_of(id));
        ctx.set_text_menu_labels(labels);
        Ok(gallery)
    });
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
