//! Cards, chips and list rows.

use ui_core::foundation::geom::{Color, Insets};
use ui_core::view::View;
use ui_core::{Cx, Id, ParentElement, Styled};
use ui_style::Style;
use ui_widgets_glass::{
    GlassCardParams, GlassCardView, GlassChip, GlassChipParams, GlassListTile, GlassListTileParams,
};
use ui_widgets_md3::{
    CardVariant, ChipKind, ChipVariant, ListLeading, ListLineCount, Md3CardView, Md3ChipView,
    Md3ListItemView,
};

use crate::pages::common::{caption, column, glass_pack, ink, muted, page, panel};

pub(crate) fn cards(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/cards");
    let glass_pack = glass_pack(pack);

    let body = |title: &str, text: &str| {
        ui_core::div()
            .column()
            .width(260.0)
            .gap(6.0)
            .child(
                ui_core::text(title)
                    .font_size(16.0)
                    .font_weight(ui_core::Weight::SEMIBOLD)
                    .color(ink(dark)),
            )
            .child(ui_core::text(text).font_size(12.0).color(muted(dark)))
    };

    let mut md3_column = column("gallery/cards/md3-col", "Material 3", dark);
    for (index, (variant, label)) in [
        (CardVariant::Elevated, "Elevated"),
        (CardVariant::Filled, "Filled"),
        (CardVariant::Outlined, "Outlined"),
    ]
    .into_iter()
    .enumerate()
    {
        md3_column = md3_column.child(
            Md3CardView::new(Id::of(("gallery/card", index)), variant, pack)
                .child(body(label, "A card groups related content and actions."))
                .view(cx),
        );
    }
    md3_column = md3_column.child(
        Md3CardView::new(
            Id::str("gallery/card/clickable"),
            CardVariant::Elevated,
            pack,
        )
        .clickable(true)
        .child(body("Clickable", "Hover and focus paint a state layer."))
        .view(cx),
    );

    let glass_column = column("gallery/cards/glass-col", "Liquid Glass", dark)
        .child(
            GlassCardView::new(
                GlassCardParams::card(Id::str("gallery/card/glass"))
                    .width(320.0)
                    .padding(Insets::all(18.0)),
                glass_pack,
            )
            .child(
                ui_core::div()
                    .column()
                    .gap(6.0)
                    .child(
                        ui_core::text("Glass card")
                            .font_size(16.0)
                            .font_weight(ui_core::Weight::SEMIBOLD)
                            .color(ink(dark)),
                    )
                    .child(
                        ui_core::text("Frosted container over the wallpaper.")
                            .font_size(12.0)
                            .color(muted(dark)),
                    ),
            )
            .view(),
        )
        .child(
            GlassCardView::new(
                GlassCardParams::card(Id::str("gallery/card/glass-solid"))
                    .solid()
                    .width(320.0)
                    .padding(Insets::all(18.0)),
                glass_pack,
            )
            .child(
                ui_core::div()
                    .column()
                    .gap(6.0)
                    .child(
                        ui_core::text("Solid card")
                            .font_size(16.0)
                            .font_weight(ui_core::Weight::SEMIBOLD)
                            .color(ink(dark)),
                    )
                    .child(
                        ui_core::text("Opaque surface, no backdrop blur.")
                            .font_size(12.0)
                            .color(muted(dark)),
                    ),
            )
            .view(),
        );

    let fluent_column = column("gallery/cards/fluent-col", "Fluent", dark).child(
        ui_core::div()
            .column()
            .width(300.0)
            .padding(Insets::all(16.0))
            .gap(6.0)
            .radius(8.0)
            .background(panel(dark))
            .border_color(if dark {
                Color::from_rgba8(70, 76, 88, 255)
            } else {
                Color::from_rgba8(214, 219, 228, 255)
            })
            .border_width(1.0)
            .child(
                ui_core::text("Fluent surface")
                    .font_size(16.0)
                    .font_weight(ui_core::Weight::SEMIBOLD)
                    .color(ink(dark)),
            )
            .child(
                ui_core::text("WinUI cards are a surface plus a 1px stroke.")
                    .font_size(12.0)
                    .color(muted(dark)),
            ),
    );

    root = root
        .child(md3_column)
        .child(fluent_column)
        .child(glass_column);
    root.into()
}

pub(crate) fn chips(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/chips");
    let glass_pack = glass_pack(pack);

    let filter = cx.use_signal(Id::str("gallery/chip/filter"), || true);
    let input = cx.use_signal(Id::str("gallery/chip/input"), || false);

    let md3_column = column("gallery/chips/md3-col", "Material 3", dark)
        .child(caption("assist and suggestion", dark))
        .child(
            ui_core::div()
                .row()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3ChipView::new(
                        Id::str("gallery/chip/assist"),
                        "Add event",
                        ChipKind::Assist,
                        pack,
                    )
                    .lead(ui_widgets::IconSource::glyph(
                        "add",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .view(cx),
                )
                .child(
                    Md3ChipView::new(
                        Id::str("gallery/chip/suggestion"),
                        "Today",
                        ChipKind::Suggestion,
                        pack,
                    )
                    .view(cx),
                ),
        )
        .child(caption("filter, elevated, input", dark))
        .child(
            ui_core::div()
                .row()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3ChipView::new(
                        Id::str("gallery/chip/filter"),
                        "Filter",
                        ChipKind::Filter,
                        pack,
                    )
                    .selected(filter.clone())
                    .view(cx),
                )
                .child(
                    Md3ChipView::new(
                        Id::str("gallery/chip/elevated"),
                        "Elevated",
                        ChipKind::Assist,
                        pack,
                    )
                    .variant(ChipVariant::Elevated)
                    .view(cx),
                )
                .child(
                    Md3ChipView::new(
                        Id::str("gallery/chip/input"),
                        "Input",
                        ChipKind::Input,
                        pack,
                    )
                    .selected(input.clone())
                    .trail(ui_widgets::IconSource::glyph(
                        "close",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .view(cx),
                ),
        )
        .child(caption("disabled", dark))
        .child(
            ui_core::div().row().cross_align(0.0).cross_pos(0.5).child(
                Md3ChipView::new(
                    Id::str("gallery/chip/disabled"),
                    "Disabled",
                    ChipKind::Assist,
                    pack,
                )
                .disabled(true)
                .view(cx),
            ),
        );

    let glass_column = column("gallery/chips/glass-col", "Liquid Glass", dark)
        .child(caption("capsules", dark))
        .child(
            ui_core::div()
                .row()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(GlassChip::new(
                    GlassChipParams::new(Id::str("gallery/chip/glass-a"), "Tag").icon(
                        ui_widgets::IconSource::glyph("label", ui_widgets::IconSet::Outlined),
                    ),
                    glass_pack,
                ))
                .child(GlassChip::new(
                    GlassChipParams::new(Id::str("gallery/chip/glass-b"), "Selected")
                        .selected(true),
                    glass_pack,
                )),
        )
        .child(
            ui_core::div()
                .row()
                .gap(8.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(GlassChip::new(
                    GlassChipParams::new(Id::str("gallery/chip/glass-c"), "Removable").deletable(),
                    glass_pack,
                ))
                .child(GlassChip::new(
                    GlassChipParams::new(Id::str("gallery/chip/glass-d"), "Disabled").disabled(),
                    glass_pack,
                )),
        );

    root = root.child(md3_column).child(glass_column);
    root.into()
}

pub(crate) fn lists(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/lists");
    let glass_pack = glass_pack(pack);

    let md3_column = column("gallery/lists/md3-col", "Material 3", dark)
        .child(caption("one, two and three line", dark))
        .child(
            Md3ListItemView::new(Id::str("gallery/list/one"), "One-line item", pack)
                .leading(ListLeading::Icon)
                .leading_icon(ui_widgets::IconSource::glyph(
                    "folder",
                    ui_widgets::IconSet::Outlined,
                ))
                .trailing(ui_widgets::IconSource::glyph(
                    "chevron_right",
                    ui_widgets::IconSet::Outlined,
                ))
                .view(cx),
        )
        .child(
            Md3ListItemView::new(Id::str("gallery/list/two"), "Two-line item", pack)
                .supporting("Supporting text")
                .leading(ListLeading::Icon)
                .leading_icon(ui_widgets::IconSource::glyph(
                    "description",
                    ui_widgets::IconSet::Outlined,
                ))
                .lines(ListLineCount::Two)
                .view(cx),
        )
        .child(
            Md3ListItemView::new(Id::str("gallery/list/three"), "Three-line item", pack)
                .overline("Overline")
                .supporting("Longer supporting text that wraps onto its own line.")
                .leading(ListLeading::Avatar)
                .lines(ListLineCount::Three)
                .trailing_text("12:30")
                .view(cx),
        )
        .child(
            Md3ListItemView::new(Id::str("gallery/list/selected"), "Selected item", pack)
                .selected(true)
                .leading(ListLeading::Icon)
                .leading_icon(ui_widgets::IconSource::glyph(
                    "check",
                    ui_widgets::IconSet::Outlined,
                ))
                .view(cx),
        );

    let glass_column = column("gallery/lists/glass-col", "Liquid Glass", dark)
        .child(caption("grouped rows", dark))
        .child(
            GlassCardView::new(
                GlassCardParams::container(Id::str("gallery/list/glass-group")).width(360.0),
                glass_pack,
            )
            .child(GlassListTile::new(
                GlassListTileParams::new(Id::str("gallery/list/glass-a"), "Wi-Fi")
                    .subtitle("Home network")
                    .leading(ui_widgets::IconSource::glyph(
                        "wifi",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .chevron(),
                glass_pack,
            ))
            .child(GlassListTile::new(
                GlassListTileParams::new(Id::str("gallery/list/glass-b"), "Bluetooth")
                    .subtitle("2 devices connected")
                    .leading(ui_widgets::IconSource::glyph(
                        "bluetooth",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .chevron(),
                glass_pack,
            ))
            .child(GlassListTile::new(
                GlassListTileParams::new(Id::str("gallery/list/glass-c"), "Still row")
                    .subtitle("No pointer affordance")
                    .still(),
                glass_pack,
            ))
            .view(),
        );

    root = root.child(md3_column).child(glass_column);
    root.into()
}
