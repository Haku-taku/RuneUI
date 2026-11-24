//! A counter in the template API, in a real window.
//!
//! One signal the app owns, a label that reads it, a button that writes it. The app is the
//! process: the runner owns the backend, the window, the router, layout, paint and the loop
//! around them.
//!
//! Run: `cargo run -p ui-platform-win32 --example counter`
//! Knobs: `COUNTER_SECONDS=n` ends the run after n seconds (default: until closed);
//! `COUNTER_DUMP=1` writes the first drawn frame to the temp directory.

#[cfg(windows)]
fn main() {
    if let Err(error) = windows_main() {
        eprintln!("counter: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("the Win32 backend is Windows only");
}

#[cfg(windows)]
use std::rc::Rc;

#[cfg(windows)]
use ui_core::{
    Color, CursorShape, Cx, ElementId, ElementTree, Id, Signal, Template, div, props_hash, text,
};
#[cfg(windows)]
use ui_platform::app::{App, AppOptions, Root, WindowCtx, WindowOptions};
#[cfg(windows)]
use ui_platform_win32::Win32Backend;

#[cfg(windows)]
const SURFACE: Color = Color::from_rgba8(0x1e, 0x1f, 0x24, 0xff);
#[cfg(windows)]
const ACCENT: Color = Color::from_rgba8(0x4c, 0x8d, 0xff, 0xff);
#[cfg(windows)]
const INK: Color = Color::from_rgba8(0xf2, 0xf3, 0xf7, 0xff);

/// A filled, clickable surface with one label.
#[cfg(windows)]
struct Button {
    label: &'static str,
    on_click: Rc<dyn Fn()>,
}

#[cfg(windows)]
impl Template for Button {
    /// The label is all a caller can vary; the closure writes the same signal cell every
    /// frame, and a closure has no comparable identity to hash anyway.
    fn props_fingerprint(&self) -> Option<u64> {
        Some(props_hash(&self.label))
    }

    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let root = div()
            .padding((8.0, 16.0))
            .background_color(ACCENT)
            .border_radius(6.0)
            .cursor(CursorShape::PointingHand)
            .child(text(self.label).font_size(14.0).color(INK))
            .declare(cx, tree);
        tree.on_click(root, {
            let on_click = self.on_click;
            move |_| on_click()
        });
        root
    }
}

/// The counter's view; the count is a signal the app owns.
#[cfg(windows)]
struct Counter {
    count: Signal<i32>,
}

#[cfg(windows)]
impl Template for Counter {
    fn declare(self, cx: &mut Cx<'_>, tree: &mut ElementTree) -> ElementId {
        let value = self.count.get();
        let count = self.count;
        div()
            .padding(24.0)
            .gap(12.0)
            .cross_align(0.0)
            .cross_pos(0.5)
            .background_color(SURFACE)
            .border_radius(12.0)
            .child(text(format!("Count: {value}")).font_size(24.0).color(INK))
            .child(Button {
                label: "Increment",
                on_click: Rc::new(move || count.update(|n| *n += 1)),
            })
            .declare(cx, tree)
    }
}

/// The process: one template window, one signal.
#[cfg(windows)]
struct CounterApp {
    count: Signal<i32>,
}

#[cfg(windows)]
impl App for CounterApp {
    fn view(&mut self, _window: &mut WindowCtx, _cx: &mut Cx<'_>) -> Root {
        Root::Template(Box::new(Counter {
            count: self.count.clone(),
        }))
    }
}

#[cfg(windows)]
fn windows_main() -> Result<(), String> {
    let seconds = std::env::var("COUNTER_SECONDS")
        .ok()
        .and_then(|value| value.parse::<f32>().ok());
    let script = ui_platform::app::Script {
        duration: seconds.map(std::time::Duration::from_secs_f32),
        dump: std::env::var_os("COUNTER_DUMP")
            .map(|_| std::env::temp_dir().join("counter_frame.ppm")),
        ..ui_platform::app::Script::default()
    };
    let options = AppOptions::new(
        WindowOptions::window("crabsnap-counter", "crabsnap — counter", (480, 260))
            .with_min_size((320, 200))
            .template(),
    )
    .with_script(script);
    ui_platform::runner::run(Box::new(Win32Backend::new()), options, |ctx| {
        let signals = ctx.signals();
        let count = Signal::new(&signals, Id::str("count"), || 0i32);
        Ok(CounterApp { count })
    })
}
