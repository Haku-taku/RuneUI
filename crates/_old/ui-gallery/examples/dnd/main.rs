//! Drag and drop through the framework: payloads out to the desktop, and in from it.
//!
//! Run: `cargo run -p ui-gallery --example dnd --release`
//!
//! The three cards on the left carry `text/plain` and ask to leave the app, so one can be
//! dragged into a text editor; the panel on the right accepts `text/*` and reports what it
//! took, whether the drag started here or in another application.

use ui_core::foundation::geom::{Color, Corners, Insets};
use ui_core::input::handlers::{DragPhase, DropPhase, EventKind};
use ui_core::layout::SizeClass;
use ui_core::{Cx, DragData, Interactive, Signal, Styled};
use ui_host::{Component, Div, Options, ParentElement, View, Weight, WindowCx, launch};

const BACKDROP: Color = Color::from_rgba8(20, 22, 28, 255);
const CARD: Color = Color::from_rgba8(38, 41, 50, 255);
const CARD_OVER: Color = Color::from_rgba8(46, 62, 74, 255);
const INK: Color = Color::from_rgba8(235, 238, 245, 255);
const MUTED: Color = Color::from_rgba8(150, 156, 170, 255);
const ACCENT: Color = Color::from_rgba8(120, 190, 255, 255);
const BORDER: Color = Color::from_rgba8(64, 69, 80, 255);

/// The three payloads the left column offers.
const NAMES: [&str; 3] = ["alpha.txt", "beta.txt", "gamma.txt"];

fn main() {
    let options = Options::new("UI drag and drop")
        .size(900.0, 560.0)
        .fonts(["Noto Sans", "Noto Sans CJK SC"]);
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| DndApp {
        log: window.signal(Vec::new()),
    }) {
        eprintln!("dnd: {error}");
        std::process::exit(1);
    }
}

/// What arrived, and how this app's own drags ended.
#[derive(Clone, Component, PartialEq)]
struct DndApp {
    log: Signal<Vec<String>>,
}

impl Component for DndApp {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let width = cx.width() as f32;
        let height = cx.height() as f32;
        let recent = self
            .log
            .get()
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        View::row()
            .size(SizeClass::fixed(width, height))
            .padding(Insets::all(24.0))
            .gap(24.0)
            .background(BACKDROP)
            .child(
                View::column()
                    .width(200.0)
                    .height(height)
                    .gap(10.0)
                    .child(
                        View::text("Drag a card out")
                            .font_size(16.0)
                            .color(INK)
                            .width(200.0),
                    )
                    .child(
                        View::text("Drop one on the panel, or into another app that accepts text.")
                            .font_size(12.0)
                            .color(MUTED)
                            .width(200.0),
                    )
                    .children(NAMES.iter().map(|name| source(name, self.log.clone()))),
            )
            .child(Zone {
                log: self.log.clone(),
            })
            .child(
                View::text(if recent.is_empty() {
                    String::from("No drops yet.")
                } else {
                    recent
                })
                .font_size(13.0)
                .color(MUTED)
                .width((width - 24.0 * 2.0 - 200.0 - 320.0 - 24.0 * 2.0).max(120.0)),
            )
    }
}

fn source(name: &'static str, log: Signal<Vec<String>>) -> Div {
    View::column()
        .size(SizeClass::fixed(200.0, 44.0))
        .padding(Insets::all(12.0))
        .background(CARD)
        .radius(Corners::all(10.0))
        .drag_data(DragData::bytes("text/plain", name))
        // The same gesture also leaves the app: dropping into an editor works.
        .drag_out()
        .child(
            View::text(name)
                .font_size(14.0)
                .font_weight(Weight::REGULAR)
                .color(INK)
                .width(176.0),
        )
        .on(
            EventKind::DragDropped | EventKind::DragCancelled,
            move |event| match event.drag {
                Some(DragPhase::Dropped {
                    target: Some(_), ..
                }) => {
                    log.update(|log| log.insert(0, format!("{name} dropped")));
                }
                Some(DragPhase::Dropped { target: None, .. }) => {
                    log.update(|log| log.insert(0, format!("{name} left the app")));
                }
                Some(DragPhase::Cancelled) => {
                    log.update(|log| log.insert(0, String::from("drag cancelled")));
                }
                _ => {}
            },
        )
}

/// The drop target; the highlight reads the routed drag target, so an external and an
/// in-app drag light it the same way.
#[derive(Clone, Component, PartialEq)]
struct Zone {
    log: Signal<Vec<String>>,
}

impl Component for Zone {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let over = cx.drag_target_in_component();
        let (fill, border) = if over {
            (CARD_OVER, ACCENT)
        } else {
            (CARD, BORDER)
        };
        let log = self.log.clone();
        View::column()
            .size(SizeClass::fixed(320.0, 240.0))
            .padding(Insets::all(18.0))
            .gap(10.0)
            .background(fill)
            .radius(Corners::all(14.0))
            .border_color(border)
            .border_width(2.0)
            // A pattern family takes its members; `text/plain` and `text/uri-list` both fit.
            .accept_drop(["text/*"])
            .child(
                View::text(if over {
                    "Release to take it"
                } else {
                    "Drop here"
                })
                .font_size(18.0)
                .color(if over { ACCENT } else { INK })
                .width(284.0),
            )
            .child(
                View::text("text, files from the desktop, and anything else that speaks text/*")
                    .font_size(12.0)
                    .color(MUTED)
                    .width(284.0),
            )
            .on(
                EventKind::DropEntered | EventKind::DropLeft | EventKind::Drop,
                move |event| match &event.drop {
                    Some(DropPhase::Entered { types, .. }) => {
                        log.update(|log| log.insert(0, format!("over: {}", types.join(", "))));
                    }
                    Some(DropPhase::Dropped(report)) => {
                        let what = report
                            .data
                            .text()
                            .map(|text| text.lines().next().unwrap_or_default().to_owned())
                            .or_else(|| report.data.types().next().map(str::to_owned))
                            .unwrap_or_else(|| String::from("an empty payload"));
                        log.update(|log| log.insert(0, format!("took {what}")));
                    }
                    Some(DropPhase::Left) | None => {}
                },
            )
    }
}
