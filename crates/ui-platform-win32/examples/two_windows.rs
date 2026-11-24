//! One process drawing two windows, through the Win32 backend's own runner.
//!
//! Run: `cargo run -p ui-platform-win32 --example two_windows --release`
//! Knobs: `TWO_WINDOWS_SECONDS=n` ends the run after n seconds (default 5).

#[cfg(windows)]
fn main() {
    if let Err(error) = windows_main() {
        eprintln!("two_windows: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("the Win32 backend is Windows only");
}

#[cfg(windows)]
fn windows_main() -> Result<(), String> {
    use std::time::Duration;

    use ui_core::geom::{Color, Corners};
    use ui_core::{Id, NodeKind, SizeClass};
    use ui_platform::app::{
        App, AppCtx, AppOptions, Root, Script, WindowCtx, WindowId, WindowOptions,
    };
    use ui_platform::Container;
    use ui_platform_win32::Win32Backend;

    /// One app, one scene per window: each window gets a colour of its own and a bar that
    /// never stops moving, so a surface stepped only on the turn that opened it fails this
    /// probe.
    struct Pulse {
        first: WindowId,
    }

    impl App for Pulse {
        fn view(&mut self, window: &mut WindowCtx, cx: &mut ui_core::cx::Cx<'_>) -> Root {
            // Reading the clock keeps frames due: a build that asked for the time must see
            // the next one, which is what makes both surfaces animate in the same loop.
            let phase = ((cx.now() * 1.2).sin() * 0.5 + 0.5) as f32;
            let (width, height) = (cx.width() as f32, cx.height() as f32);
            let accent = if window.id() == self.first {
                Color::from_rgba8(120, 190, 255, 255)
            } else {
                Color::from_rgba8(255, 140, 120, 255)
            };
            Root::Element(Box::new(
                Container::new(Id::str("root"), NodeKind::Column)
                    .size(SizeClass::fixed(width, height))
                    .background(accent, Corners::ZERO)
                    .child(Box::new(
                        Container::new(Id::str("bar"), NodeKind::Row)
                            .size(SizeClass::fixed(24.0 + phase * (width - 48.0), 24.0))
                            .background(Color::from_rgba8(20, 22, 28, 255), Corners::all(12.0)),
                    )),
            ))
        }

        fn quit(&mut self, ctx: &mut AppCtx) {
            // Both windows stay open until the script ends, so both are live at exit.
            println!("{} window(s) still open at exit", ctx.windows().len());
            for output in ctx.outputs() {
                println!(
                    "output {}: {}x{} at ({}, {}) scale {} refresh {} mHz rotated {}",
                    output.name,
                    output.width,
                    output.height,
                    output.x,
                    output.y,
                    output.scale,
                    output.refresh_mhz,
                    output.rotated
                );
            }
        }
    }

    let seconds = std::env::var("TWO_WINDOWS_SECONDS")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(5.0);
    let options = AppOptions::new(WindowOptions::window(
        "crabsnap-two-windows",
        "crabsnap — first window",
        (640, 400),
    ))
    .with_script(Script {
        duration: Some(Duration::from_secs_f32(seconds)),
        heartbeat: true,
        ..Script::default()
    });
    ui_platform::runner::run(
        Box::new(Win32Backend::new()),
        options,
        |ctx| {
            let first = ctx
                .windows()
                .first()
                .copied()
                .ok_or("the first window was not opened")?;
            let second = ctx
                .open_window(WindowOptions::window(
                    "crabsnap-two-windows",
                    "crabsnap — second window",
                    (420, 320),
                ))
                .id();
            println!("opened windows {first:?} and {second:?}");
            Ok(Pulse { first })
        },
    )
}
