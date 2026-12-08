use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use ui_core::{Event, Id, Point, Signal, SignalStore};
use ui_platform::template_frame::TemplateFrame;
use ui_platform::text_pass::TextPass;

use crate::app::GalleryApp;
use crate::pages::Page;

pub(crate) fn run() {
    eprintln!(
        "storage: View={} RootAttributes={} StyleSink={} bytes",
        std::mem::size_of::<ui_core::View>(),
        std::mem::size_of::<ui_core::RootAttributes>(),
        std::mem::size_of::<ui_core::style::StyleSink>(),
    );
    let mut text = TextPass::with_stack(&["Noto Sans", "Noto Sans CJK SC"]);
    assert!(text.register(
        ui_widgets::SF_SYMBOLS_FAMILY,
        Arc::from(include_bytes!("../../../assets/fonts/SFSymbols.ttf").as_slice()),
    ));
    assert!(text.register(
        ui_widgets_fluent::glyphs::ICON_FAMILY,
        Arc::from(include_bytes!("../../../assets/fonts/FluentSystemIcons-Regular.ttf").as_slice()),
    ));
    let text = Rc::new(RefCell::new(text));
    let signals = SignalStore::shared();
    let page = Signal::new(&signals, Id::str("benchmark/page"), || Page::Buttons);
    let app = GalleryApp {
        page: page.clone(),
        dark: Signal::new(&signals, Id::str("benchmark/dark"), || false),
        clicks: Signal::new(&signals, Id::str("benchmark/clicks"), || 0),
    };
    let mut frame = TemplateFrame::with_text(text, signals);
    let requested = std::env::args()
        .nth(2)
        .and_then(|slug| Page::from_slug(&slug));
    let samples = std::env::var("GALLERY_BENCH_FRAMES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(120)
        .max(1);
    let mut number = 0_u64;
    for entry in Page::GROUPS.iter().flat_map(|group| group.iter()).copied() {
        if requested.is_some_and(|requested| requested != entry) {
            continue;
        }
        page.set(entry);
        let mut times = Vec::with_capacity(samples);
        let mut cold_ms = 0.0;
        for sample in 0..samples + 10 {
            number += 1;
            let pointer = Point::new(380.0 + (sample % 240) as f32, 205.0);
            frame.handle(&Event::PointerMoved { pos: pointer });
            let started = Instant::now();
            frame.build(
                (1920, 1080),
                1.0,
                number as f64 / 60.0,
                1.0 / 60.0,
                Some(pointer),
                |_| app.clone().into(),
            );
            let milliseconds = started.elapsed().as_secs_f64() * 1000.0;
            if sample == 0 {
                cold_ms = milliseconds;
            }
            if sample >= 10 {
                times.push(milliseconds);
            }
            frame.skip();
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{} nodes={} cold={cold_ms:.3}ms median={:.3}ms p95={:.3}ms max={:.3}ms",
            entry.title(),
            frame.node_count(),
            times[times.len() / 2],
            times[(times.len() - 1) * 95 / 100],
            times[times.len() - 1],
        );
    }
}
