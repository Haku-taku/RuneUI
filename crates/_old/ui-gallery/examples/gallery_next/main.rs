//! The retained acceptance gallery: the migration target for the legacy gallery.
//!
//! The shell, its navigation and every page are built from `View`, and the design kits
//! contribute retained controls only. A page that has not been ported yet reports so
//! instead of borrowing the legacy `Decl` protocol.
//!
//! Run: `cargo run -p ui-gallery --example gallery_next --release`

mod app;
mod benchmark;
mod pages;
mod shell;

use ui_host::{Options, WindowCx, launch};
use ui_widgets::SF_SYMBOLS_FAMILY;
use ui_widgets_fluent::glyphs::ICON_FAMILY;

use crate::app::GalleryApp;
use crate::pages::Page;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--bench") {
        benchmark::run();
        return;
    }
    let initial = std::env::args()
        .nth(1)
        .and_then(|slug| Page::from_slug(&slug))
        .unwrap_or(Page::Buttons);
    let options = Options::new("UI gallery (retained)")
        .size(1500.0, 1000.0)
        .min_size(1000.0, 700.0)
        .fonts(["Noto Sans", "Noto Sans CJK SC"])
        // Neither face is installed on a typical Linux host: the glass controls draw
        // SF Symbols and the Fluent controls draw their own icon face.
        .face(
            SF_SYMBOLS_FAMILY,
            include_bytes!("../../../assets/fonts/SFSymbols.ttf"),
        )
        .face(
            ICON_FAMILY,
            include_bytes!("../../../assets/fonts/FluentSystemIcons-Regular.ttf"),
        );
    if let Err(error) = launch(options, move |window: &mut WindowCx<'_>| GalleryApp {
        page: window.signal(initial),
        dark: window.signal(false),
        clicks: window.signal(0_u32),
    }) {
        eprintln!("gallery_next: {error}");
        std::process::exit(1);
    }
}
