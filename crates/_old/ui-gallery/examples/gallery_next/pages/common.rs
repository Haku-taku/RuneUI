//! Shared palette and column scaffolding for the retained gallery pages.

use ui_core::foundation::geom::{Color, Insets};
use ui_core::{Div, Id, NodeElement, ParentElement, Styled};
use ui_style::Style;

pub(crate) fn fluent_pack(pack: &Style) -> &'static Style {
    ui_widgets_fluent::pack_of(pack.appearance().unwrap_or(ui_design::Appearance::Light))
}

pub(crate) fn glass_pack(pack: &Style) -> &'static Style {
    ui_widgets_glass::pack_of(pack.appearance().unwrap_or(ui_design::Appearance::Light))
}

pub(crate) fn ink(dark: bool) -> Color {
    if dark {
        Color::from_rgba8(235, 238, 245, 255)
    } else {
        Color::from_rgba8(28, 31, 37, 255)
    }
}

pub(crate) fn muted(dark: bool) -> Color {
    if dark {
        Color::from_rgba8(150, 156, 170, 255)
    } else {
        Color::from_rgba8(96, 104, 120, 255)
    }
}

pub(crate) fn panel(dark: bool) -> Color {
    if dark {
        Color::from_rgba8(30, 33, 39, 255)
    } else {
        Color::from_rgba8(250, 251, 253, 255)
    }
}

pub(crate) fn column(id: &'static str, title: &str, dark: bool) -> Div {
    ui_core::div()
        .column()
        .node_id(Id::str(id))
        .width(380.0)
        .padding(Insets::all(16.0))
        .gap(12.0)
        .radius(16.0)
        .background(panel(dark))
        .child(
            ui_core::text(title)
                .font_size(16.0)
                .font_weight(ui_core::Weight::SEMIBOLD)
                .color(ink(dark)),
        )
}

pub(crate) fn caption(text: &str, dark: bool) -> ui_core::Text {
    ui_core::text(text).font_size(11.0).color(muted(dark))
}

pub(crate) fn page(id: &'static str) -> Div {
    ui_core::div()
        .row()
        .node_id(Id::str(id))
        .fill()
        .gap(20.0)
        .cross_align(0.0)
        .cross_pos(0.0)
}
