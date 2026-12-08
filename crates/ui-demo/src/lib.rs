//! The bootstrap every showcase app shares: the window it opens, the faces it draws with,
//! and the knobs a scripted run reads.
//!
//! Knobs: `DEMO_CPU=1`, `DEMO_SECONDS=n`, `DEMO_CLOSE_AFTER=n`, `DEMO_WALLPAPER=path`,
//! `DEMO_CLICK=x,y;x,y`, `DEMO_DRAG=x1,y1,x2,y2`, `DEMO_TYPE=text`, `DEMO_DUMP=1`,
//! `DEMO_HEARTBEAT=1`, `EXITDBG=1`.

use std::path::PathBuf;
use std::time::Duration;

use ui_core::render::draw::ImageEntry;
use ui_host::compat::App;
use ui_host::{AppOptions, FontFace, LanguagePolicy, RendererOptions, Script, WindowOptions};

/// The texture id a root refers to for the wallpaper, so the renderer caches one upload.
pub const WALLPAPER: u64 = 0x7761_6c6c_7061_7065;

/// The faces every showcase app draws with; the family names stay with the crates that
/// own them, so this crate needs neither widget crate to ship the bytes.
pub const SF_SYMBOLS: &[u8] = include_bytes!("../../assets/fonts/SFSymbols.ttf");
pub const INTER: &[u8] = include_bytes!("../../assets/fonts/InterVariable.ttf");
pub const FLUENT_ICONS: &[u8] = include_bytes!("../../assets/fonts/FluentSystemIcons-Regular.ttf");

/// One showcase app: the window it opens, the faces it draws with, and the photo behind it.
pub struct Demo {
    title: &'static str,
    app_id: &'static str,
    width: u32,
    height: u32,
    stack: &'static [&'static str],
    fonts: Vec<(&'static str, &'static [u8])>,
    wallpaper: Option<String>,
}

impl Demo {
    pub fn new(title: &'static str, app_id: &'static str, width: u32, height: u32) -> Self {
        Self {
            title,
            app_id,
            width,
            height,
            stack: &[],
            fonts: Vec::new(),
            wallpaper: None,
        }
    }

    /// The family stack every run resolves through, in fallback order.
    pub fn stack(mut self, families: &'static [&'static str]) -> Self {
        self.stack = families;
        self
    }

    /// A face the app carries itself; the engine ships none.
    pub fn font(mut self, family: &'static str, bytes: &'static [u8]) -> Self {
        self.fonts.push((family, bytes));
        self
    }

    /// The photo behind the shell; `DEMO_WALLPAPER` overrides it.
    pub fn wallpaper(mut self, path: &str) -> Self {
        self.wallpaper = Some(path.to_string());
        self
    }

    /// Open the window and run `app` until it closes or the script ends.
    pub fn run<A: App + 'static>(self, app: A) {
        if std::env::var_os("EXITDBG").is_some() {
            ui_host::allow_debugger();
        }
        let mut options = AppOptions::new(WindowOptions::window(
            self.app_id,
            self.title,
            (self.width, self.height),
        ))
        .with_stack(self.stack.iter().copied())
        .with_languages(LanguagePolicy::System)
        .with_renderer(RendererOptions {
            uncapped: false,
            cpu_presenter: std::env::var_os("DEMO_CPU").is_some(),
            supersample: 1,
        })
        .with_script(script());
        for (family, bytes) in &self.fonts {
            options.fonts.push(FontFace {
                name: family.to_string(),
                data: (*bytes).into(),
            });
        }
        if let Some(photo) = wallpaper(self.wallpaper.as_deref()) {
            options.images.push(photo);
        }
        if let Err(error) = ui_host::compat::run(options, |_ctx| Ok(app)) {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

/// The photo, if one is named and readable. A missing file leaves the flat surface, so an
/// app still runs on a machine that does not have this image.
pub fn wallpaper(configured: Option<&str>) -> Option<ImageEntry> {
    let path = std::env::var("DEMO_WALLPAPER")
        .ok()
        .or_else(|| configured.map(str::to_string))?;
    match decode(&path) {
        Some(entry) => Some(entry),
        None => {
            eprintln!("wallpaper: {path} could not be read; the window keeps its flat surface");
            None
        }
    }
}

/// Straight-alpha RGBA8, which is what `ImageEntry` carries and what the shader samples.
fn decode(path: &str) -> Option<ImageEntry> {
    let image = image::open(path).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    Some(ImageEntry {
        id: WALLPAPER,
        width,
        height,
        source: ui_core::render::draw::ImageSource::Pixels(std::sync::Arc::new(image.into_raw())),
        colour: ui_core::foundation::colour::ContentColour::SDR,
        sampling: ui_core::render::draw::Sampling::Smooth,
    })
}

fn lifetime() -> f32 {
    std::env::var("DEMO_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3600.0)
}

fn close_after() -> Option<f32> {
    std::env::var("DEMO_CLOSE_AFTER")
        .ok()
        .and_then(|s| s.parse().ok())
}

/// `DEMO_CLICK=x,y;x,y` presses and releases at each point, in order, after the first frame.
fn clicks() -> Vec<ui_core::foundation::geom::Point> {
    let Ok(raw) = std::env::var("DEMO_CLICK") else {
        return Vec::new();
    };
    raw.split(';')
        .filter_map(|pair| {
            let (x, y) = pair.split_once(',')?;
            Some(ui_core::foundation::geom::Point::new(
                x.trim().parse().ok()?,
                y.trim().parse().ok()?,
            ))
        })
        .collect()
}

/// `DEMO_DRAG=x1,y1,x2,y2` presses at the first point, travels to the second and releases —
/// the gesture a click cannot express.
fn drag() -> Option<(
    ui_core::foundation::geom::Point,
    ui_core::foundation::geom::Point,
)> {
    let raw = std::env::var("DEMO_DRAG").ok()?;
    let v: Vec<f32> = raw
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    (v.len() == 4).then(|| {
        (
            ui_core::foundation::geom::Point::new(v[0], v[1]),
            ui_core::foundation::geom::Point::new(v[2], v[3]),
        )
    })
}

/// `DEMO_TYPE=text` types into the input the preceding `DEMO_CLICK` focused.
fn typed() -> Option<String> {
    std::env::var("DEMO_TYPE").ok().filter(|s| !s.is_empty())
}

/// `DEMO_DUMP=1` writes the first drawn frame into the temp directory.
fn dump_path() -> Option<PathBuf> {
    std::env::var_os("DEMO_DUMP").map(|_| std::env::temp_dir().join("demo_frame.ppm"))
}

/// The scripted run: one event per frame, so every press lands on a laid-out tree.
fn script() -> Script {
    let button = ui_core::PointerButton::Primary;
    let mut events = Vec::new();
    for at in clicks() {
        events.push(ui_core::Event::PointerMoved { pos: at });
        events.push(ui_core::Event::PointerPressed { pos: at, button });
        events.push(ui_core::Event::PointerReleased { pos: at, button });
    }
    if let Some((from, to)) = drag() {
        events.push(ui_core::Event::PointerMoved { pos: from });
        events.push(ui_core::Event::PointerPressed { pos: from, button });
        // Several steps rather than one jump: the header only lifts after the threshold,
        // and the strip reflows from the moves it is given.
        const STEPS: usize = 8;
        for k in 1..=STEPS {
            let t = k as f32 / STEPS as f32;
            events.push(ui_core::Event::PointerMoved {
                pos: ui_core::foundation::geom::Point::new(
                    from.x + (to.x - from.x) * t,
                    from.y + (to.y - from.y) * t,
                ),
            });
        }
        events.push(ui_core::Event::PointerReleased { pos: to, button });
    }
    if let Some(text) = typed() {
        events.push(ui_core::Event::Text(text));
    }
    Script {
        events,
        duration: Some(Duration::from_secs_f32(lifetime())),
        close_after: close_after().map(Duration::from_secs_f32),
        dump: dump_path(),
        heartbeat: std::env::var_os("DEMO_HEARTBEAT").is_some(),
        ..Script::default()
    }
}
