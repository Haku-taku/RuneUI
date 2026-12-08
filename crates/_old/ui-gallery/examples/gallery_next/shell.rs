//! The gallery shell: a page list on the left and the selected page on the right.

use ui_core::foundation::geom::{Color, Insets};
use ui_core::input::handlers::EventKind;
use ui_core::layout::{AxisSize, Clip, Grow, Overflow, SizeClass};
use ui_core::view::View;
use ui_core::{
    CursorShape, Div, Focusability, Id, Interactive, NodeElement, ParentElement, Signal, Styled,
};
use ui_style::Style;

use crate::app::GalleryPage;
use crate::pages::Page;

const NAV_W: f32 = 280.0;

fn palette(dark: bool) -> (Color, Color, Color, Color) {
    if dark {
        (
            Color::from_rgba8(18, 20, 24, 255),
            Color::from_rgba8(28, 31, 37, 255),
            Color::from_rgba8(235, 238, 245, 255),
            Color::from_rgba8(150, 156, 170, 255),
        )
    } else {
        (
            Color::from_rgba8(247, 249, 252, 255),
            Color::from_rgba8(255, 255, 255, 255),
            Color::from_rgba8(28, 31, 37, 255),
            Color::from_rgba8(96, 104, 120, 255),
        )
    }
}

pub(crate) fn frame(
    page: Page,
    dark: bool,
    pack: &Style,
    page_signal: &Signal<Page>,
    dark_signal: &Signal<bool>,
    clicks: &Signal<u32>,
) -> View {
    let (backdrop, panel, ink, muted) = palette(dark);
    ui_core::div()
        .row()
        .class("gallery-shell")
        .fill()
        .background(backdrop)
        .child(sidebar(page, dark, page_signal))
        .child(
            ui_core::div()
                .column()
                .node_id(Id::str("gallery/content"))
                .size(SizeClass {
                    width: AxisSize::fill(0.0, 0.0),
                    height: AxisSize::fill(0.0, 0.0),
                    grow_x: Grow::Yes,
                    grow_y: Grow::Yes,
                })
                .padding(Insets::all(24.0))
                .gap(16.0)
                .child(toolbar(page, dark, ink, muted, dark_signal))
                .child(
                    ui_core::div()
                        .column()
                        .node_id(Id::str("gallery/page"))
                        .fill()
                        .clip(Clip {
                            x: Overflow::Scroll,
                            y: Overflow::Scroll,
                        })
                        .sense(ui_core::Sense::SCROLL_OWNED)
                        .background(panel)
                        .padding(Insets::all(20.0))
                        .child(GalleryPage {
                            page,
                            dark,
                            pack: pack.clone(),
                            clicks: clicks.clone(),
                        }),
                ),
        )
        .into()
}

fn sidebar(page: Page, dark: bool, page_signal: &Signal<Page>) -> Div {
    let (backdrop, _panel, ink, muted) = palette(dark);
    let mut list = ui_core::div()
        .column()
        .node_id(Id::str("gallery/nav"))
        .size(SizeClass::fixed(NAV_W, 0.0))
        .padding(Insets {
            left: 12.0,
            top: 16.0,
            right: 12.0,
            bottom: 16.0,
        })
        .gap(2.0)
        .background(backdrop);
    for (index, group) in Page::GROUPS.iter().enumerate() {
        if index > 0 {
            list = list.child(
                ui_core::div()
                    .column()
                    .size(SizeClass::fixed(NAV_W - 24.0, 1.0))
                    .margin(Insets {
                        left: 8.0,
                        top: 6.0,
                        right: 8.0,
                        bottom: 6.0,
                    })
                    .background(if dark {
                        Color::from_rgba8(60, 65, 76, 255)
                    } else {
                        Color::from_rgba8(222, 226, 234, 255)
                    }),
            );
        }
        for entry in *group {
            let selected = *entry == page;
            let target = *entry;
            let signal = page_signal.clone();
            let row = ui_core::div()
                .row()
                .node_id(entry.nav_id())
                .width(NAV_W - 24.0)
                .height(34.0)
                .padding(Insets {
                    left: 12.0,
                    top: 0.0,
                    right: 12.0,
                    bottom: 0.0,
                })
                .cross_align(0.0)
                .cross_pos(0.0)
                .radius(8.0)
                .background(if selected {
                    if dark {
                        Color::from_rgba8(57, 68, 86, 255)
                    } else {
                        Color::from_rgba8(226, 235, 248, 255)
                    }
                } else {
                    Color::TRANSPARENT
                })
                .sense(ui_core::Sense::HOVER | ui_core::Sense::CLICK)
                .focusability(Focusability::Sequential)
                .cursor(CursorShape::PointingHand)
                .on(EventKind::Click, move |_| signal.set(target))
                .child(
                    ui_core::text(entry.title())
                        .font_size(13.0)
                        .color(if selected { ink } else { muted }),
                );
            list = list.child(row);
        }
    }
    ui_core::div()
        .column()
        .node_id(Id::str("gallery/nav-scroll"))
        .size(SizeClass::fixed(NAV_W, 0.0))
        .fill()
        .clip(Clip {
            x: Overflow::Hidden,
            y: Overflow::Scroll,
        })
        .sense(ui_core::Sense::SCROLL_OWNED)
        .child(list)
}

fn toolbar(page: Page, dark: bool, ink: Color, muted: Color, dark_signal: &Signal<bool>) -> Div {
    let toggle = dark_signal.clone();
    ui_core::div()
        .row()
        .node_id(Id::str("gallery/toolbar"))
        .fill()
        .height(44.0)
        .cross_align(0.0)
        .cross_pos(0.5)
        .gap(12.0)
        .child(
            ui_core::text(page.title())
                .font_size(24.0)
                .font_weight(ui_core::Weight::SEMIBOLD)
                .color(ink),
        )
        .child(
            ui_core::text(if dark { "dark" } else { "light" })
                .font_size(12.0)
                .color(muted),
        )
        .child(
            ui_core::div()
                .row()
                .node_id(Id::str("gallery/theme-toggle"))
                .height(30.0)
                .padding(Insets {
                    left: 14.0,
                    top: 0.0,
                    right: 14.0,
                    bottom: 0.0,
                })
                .cross_align(0.0)
                .cross_pos(0.5)
                .radius(15.0)
                .background(if dark {
                    Color::from_rgba8(56, 62, 74, 255)
                } else {
                    Color::from_rgba8(228, 232, 240, 255)
                })
                .sense(ui_core::Sense::CLICK)
                .focusability(Focusability::Sequential)
                .cursor(CursorShape::PointingHand)
                .on(EventKind::Click, move |_| toggle.set(!toggle.get()))
                .child(ui_core::text("Appearance").font_size(12.0).color(ink)),
        )
}
