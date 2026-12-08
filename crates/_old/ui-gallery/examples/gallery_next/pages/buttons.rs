//! Buttons across the three design kits, all built from retained views.

use ui_core::view::View;
use ui_core::{Cx, Div, Id, NodeElement, ParentElement, Signal, Styled};
use ui_style::Style;
use ui_widgets_fluent::FluentButtonView;
use ui_widgets_glass::{GlassButton, GlassButtonParams, GlassButtonStyle};
use ui_widgets_md3::{
    ButtonSize, ButtonStyle, ButtonToggle, IconButtonSize, IconButtonStyle, IconButtonWidth,
    Md3ButtonView, Md3IconButtonView,
};

use crate::pages::common::{caption, column, fluent_pack, glass_pack, muted, page};

pub(crate) fn view(dark: bool, pack: &Style, clicks: &Signal<u32>, cx: &mut Cx<'_>) -> View {
    let fluent = fluent_pack(pack);
    let glass = glass_pack(pack);
    ui_core::div()
        .row()
        .node_id(Id::str("gallery/buttons"))
        .fill()
        .gap(20.0)
        .cross_align(0.0)
        .cross_pos(0.0)
        .child(md3_column(dark, pack, clicks, cx))
        .child(fluent_column(dark, fluent, cx))
        .child(glass_column(dark, glass))
        .into()
}

pub(crate) fn icon_buttons(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let fluent = fluent_pack(pack);
    let mut root = page("gallery/icon-buttons");
    let selected = cx.use_signal(Id::str("gallery/iconbtn/selected"), || true);

    let mut styles = column("gallery/iconbtn/styles", "Styles", dark)
        .child(caption("standard, filled, tonal, outlined", dark));
    for (index, (style, glyph)) in [
        (IconButtonStyle::Standard, "favorite_border"),
        (IconButtonStyle::Filled, "favorite"),
        (IconButtonStyle::Tonal, "bookmark"),
        (IconButtonStyle::Outlined, "info"),
    ]
    .into_iter()
    .enumerate()
    {
        styles = styles.child(
            ui_core::div()
                .row()
                .gap(10.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3IconButtonView::new(
                        Id::of(("gallery/iconbtn/style", index)),
                        ui_widgets::IconSource::glyph(glyph, ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .style(style)
                    .view(cx),
                )
                .child(
                    ui_core::text(format!("{:?}", style))
                        .font_size(11.0)
                        .color(muted(dark)),
                ),
        );
    }
    styles = styles.child(caption("sizes", dark)).child(
        ui_core::div()
            .row()
            .gap(10.0)
            .cross_align(0.0)
            .cross_pos(0.5)
            .child(
                Md3IconButtonView::new(
                    Id::str("gallery/iconbtn/xs"),
                    ui_widgets::IconSource::glyph("add", ui_widgets::IconSet::Outlined),
                    pack,
                )
                .size(IconButtonSize::XSmall)
                .view(cx),
            )
            .child(
                Md3IconButtonView::new(
                    Id::str("gallery/iconbtn/sm"),
                    ui_widgets::IconSource::glyph("add", ui_widgets::IconSet::Outlined),
                    pack,
                )
                .size(IconButtonSize::Small)
                .view(cx),
            )
            .child(
                Md3IconButtonView::new(
                    Id::str("gallery/iconbtn/lg"),
                    ui_widgets::IconSource::glyph("add", ui_widgets::IconSet::Outlined),
                    pack,
                )
                .size(IconButtonSize::Large)
                .view(cx),
            ),
    );

    let states = column("gallery/iconbtn/states", "States", dark)
        .child(caption("toggle, wide and disabled", dark))
        .child(
            ui_core::div()
                .row()
                .gap(10.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3IconButtonView::new(
                        Id::str("gallery/iconbtn/toggle"),
                        ui_widgets::IconSource::glyph("star", ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .style(IconButtonStyle::Filled)
                    .selected(selected.clone())
                    .view(cx),
                )
                .child(
                    Md3IconButtonView::new(
                        Id::str("gallery/iconbtn/wide"),
                        ui_widgets::IconSource::glyph("menu", ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .width(IconButtonWidth::Wide)
                    .view(cx),
                )
                .child(
                    Md3IconButtonView::new(
                        Id::str("gallery/iconbtn/disabled"),
                        ui_widgets::IconSource::glyph("delete", ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .disabled(true)
                    .view(cx),
                ),
        )
        .child(caption(
            "an app-owned `Signal<bool>` drives the toggle.",
            dark,
        ));

    root = root.child(styles).child(states).child(
        column("gallery/iconbtn/fluent", "Fluent", dark)
            .child(caption("icon-only Fluent buttons", dark))
            .child(
                ui_core::div()
                    .row()
                    .gap(8.0)
                    .cross_align(0.0)
                    .cross_pos(0.5)
                    .child(
                        FluentButtonView::new(Id::str("gallery/iconbtn/fluent-a"), "Pin", fluent)
                            .view(cx),
                    )
                    .child(
                        FluentButtonView::new(Id::str("gallery/iconbtn/fluent-b"), "Save", fluent)
                            .variant(ui_widgets_fluent::ButtonVariant::Accent)
                            .view(cx),
                    ),
            ),
    );
    root.into()
}

fn md3_column(dark: bool, pack: &Style, clicks: &Signal<u32>, cx: &mut Cx<'_>) -> Div {
    let mut column = column("gallery/buttons/md3", "Material 3", dark);
    let mut styles = ui_core::div()
        .row()
        .fill()
        .gap(8.0)
        .cross_align(0.0)
        .cross_pos(0.5);
    for (i, style) in [
        ButtonStyle::Filled,
        ButtonStyle::Elevated,
        ButtonStyle::Tonal,
        ButtonStyle::Outlined,
        ButtonStyle::Text,
    ]
    .into_iter()
    .enumerate()
    {
        styles = styles.child(
            Md3ButtonView::new(
                Id::of(("gallery/btn", i)),
                match style {
                    ButtonStyle::Filled => "Filled",
                    ButtonStyle::Elevated => "Elevated",
                    ButtonStyle::Tonal => "Tonal",
                    ButtonStyle::Outlined => "Outlined",
                    _ => "Text",
                },
                style,
                ButtonSize::Base,
                pack,
            )
            .view(cx),
        );
    }
    let count = clicks.clone();
    let readout = clicks.clone();
    column = column
        .child(caption("styles", dark))
        .child(styles)
        .child(caption("sizes", dark))
        .child(
            ui_core::div()
                .row()
                .fill()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3ButtonView::new(
                        Id::str("gallery/btn/xs"),
                        "XSmall",
                        ButtonStyle::Filled,
                        ButtonSize::XSmall,
                        pack,
                    )
                    .view(cx),
                )
                .child(
                    Md3ButtonView::new(
                        Id::str("gallery/btn/s"),
                        "Small",
                        ButtonStyle::Filled,
                        ButtonSize::Small,
                        pack,
                    )
                    .view(cx),
                )
                .child(
                    Md3ButtonView::new(
                        Id::str("gallery/btn/l"),
                        "Large",
                        ButtonStyle::Filled,
                        ButtonSize::Large,
                        pack,
                    )
                    .view(cx),
                ),
        )
        .child(caption("toggle and icon", dark))
        .child(
            ui_core::div()
                .row()
                .fill()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3ButtonView::new(
                        Id::str("gallery/btn/toggle"),
                        "Selected",
                        ButtonStyle::Filled,
                        ButtonSize::Base,
                        pack,
                    )
                    .toggle(ButtonToggle::Selected)
                    .view(cx),
                )
                .child(
                    Md3ButtonView::new(
                        Id::str("gallery/btn/icon"),
                        "Add",
                        ButtonStyle::Tonal,
                        ButtonSize::Base,
                        pack,
                    )
                    .icon(ui_widgets::IconSource::glyph(
                        "add",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .view(cx),
                )
                .child(
                    Md3ButtonView::new(
                        Id::str("gallery/btn/disabled"),
                        "Disabled",
                        ButtonStyle::Filled,
                        ButtonSize::Base,
                        pack,
                    )
                    .disabled(true)
                    .view(cx),
                ),
        )
        .child(caption("icon buttons", dark))
        .child(
            ui_core::div()
                .row()
                .fill()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3IconButtonView::new(
                        Id::str("gallery/iconbtn/filled"),
                        ui_widgets::IconSource::glyph("add", ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .style(IconButtonStyle::Filled)
                    .view(cx),
                )
                .child(
                    Md3IconButtonView::new(
                        Id::str("gallery/iconbtn/tonal"),
                        ui_widgets::IconSource::glyph("settings", ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .style(IconButtonStyle::Tonal)
                    .view(cx),
                )
                .child(
                    Md3IconButtonView::new(
                        Id::str("gallery/iconbtn/outlined"),
                        ui_widgets::IconSource::glyph("favorite", ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .style(IconButtonStyle::Outlined)
                    .view(cx),
                ),
        )
        .child(
            ui_core::div()
                .row()
                .fill()
                .gap(12.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3ButtonView::new(
                        Id::str("gallery/btn/count"),
                        "Click me",
                        ButtonStyle::Filled,
                        ButtonSize::Base,
                        pack,
                    )
                    .on_click(move || count.update(|value| *value += 1))
                    .view(cx),
                )
                .child(
                    ui_core::text(format!("{} clicks", readout.get()))
                        .font_size(12.0)
                        .color(muted(dark)),
                ),
        );
    column
}

fn fluent_column(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> Div {
    let mut column = column("gallery/buttons/fluent", "Fluent", dark);
    for (i, (label, variant)) in [
        ("Default", ui_widgets_fluent::ButtonVariant::Default),
        ("Accent", ui_widgets_fluent::ButtonVariant::Accent),
        ("Subtle", ui_widgets_fluent::ButtonVariant::Subtle),
        ("Text link", ui_widgets_fluent::ButtonVariant::TextLink),
    ]
    .into_iter()
    .enumerate()
    {
        column = column.child(
            ui_core::div()
                .row()
                .fill()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    FluentButtonView::new(Id::of(("gallery/fluent-btn", i)), label, pack)
                        .variant(variant)
                        .view(cx),
                ),
        );
    }
    column = column.child(
        ui_core::div()
            .row()
            .fill()
            .gap(8.0)
            .cross_align(0.0)
            .cross_pos(0.5)
            .child(
                FluentButtonView::new(Id::str("gallery/fluent-btn/disabled"), "Disabled", pack)
                    .disabled(true)
                    .view(cx),
            )
            .child(
                FluentButtonView::new(Id::str("gallery/fluent-btn/wide"), "Fill width", pack)
                    .fill_width(true)
                    .view(cx),
            ),
    );
    column
}

fn glass_column(dark: bool, pack: &Style) -> Div {
    let column = column("gallery/buttons/glass", "Liquid Glass", dark);
    let mut icons = ui_core::div()
        .row()
        .fill()
        .gap(10.0)
        .cross_align(0.0)
        .cross_pos(0.5);
    for (i, (glyph, style)) in [
        ("add", GlassButtonStyle::Filled),
        ("settings", GlassButtonStyle::Prominent),
        ("favorite", GlassButtonStyle::Transparent),
    ]
    .into_iter()
    .enumerate()
    {
        let mut params = GlassButtonParams::icon(
            Id::of(("gallery/glass-icon", i)),
            ui_widgets::IconSource::glyph(glyph, ui_widgets::IconSet::Outlined),
        );
        params.style = style;
        icons = icons.child(GlassButton::new_view(params, pack));
    }
    let mut labels = ui_core::div()
        .row()
        .fill()
        .gap(10.0)
        .cross_align(0.0)
        .cross_pos(0.5);
    for (i, text) in ["Continue", "Cancel"].into_iter().enumerate() {
        labels = labels.child(GlassButton::new_view(
            GlassButtonParams::labelled(Id::of(("gallery/glass-label", i)), None, text),
            pack,
        ));
    }
    column
        .child(caption("icon buttons", dark))
        .child(icons)
        .child(caption("capsules", dark))
        .child(labels)
}
