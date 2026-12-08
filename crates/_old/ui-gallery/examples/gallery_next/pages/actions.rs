//! Tabs, segmented buttons, FABs and connected button groups.

use ui_core::view::View;
use ui_core::{Cx, Id, ParentElement, Styled};
use ui_style::Style;
use ui_widgets_md3::spec::ButtonGroupConnectedSize;
use ui_widgets_md3::{
    ButtonSize, ButtonStyle, FabColor, FabMenuColour, FabSize, Md3ButtonGroupView, Md3ButtonView,
    Md3FabMenuView, Md3FabView, Md3SegmentedButtonView, Md3SplitButtonView, Md3TabBarView,
    SplitButtonSize,
};

use crate::pages::common::{caption, column, page};

pub(crate) fn tabs(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/tabs");

    let selected = cx.use_signal(Id::str("gallery/tabs/selected"), || 0_usize);
    let disabled = cx.use_signal(Id::str("gallery/tabs/disabled"), || 0_usize);

    root = root.child(
        column("gallery/tabs/md3-col", "Material 3", dark)
            .child(caption("primary tabs", dark))
            .child(
                Md3TabBarView::new(Id::str("gallery/tabs/bar"), selected.clone(), pack)
                    .tab(Id::str("gallery/tabs/one"), "Overview")
                    .tab(Id::str("gallery/tabs/two"), "Activity")
                    .tab(Id::str("gallery/tabs/three"), "Settings")
                    .view(cx),
            )
            .child(caption("with icons", dark))
            .child(
                Md3TabBarView::new(Id::str("gallery/tabs/bar-icons"), disabled.clone(), pack)
                    .tab_icon(
                        Id::str("gallery/tabs/i-one"),
                        "Home",
                        ui_widgets::IconSource::glyph("home", ui_widgets::IconSet::Outlined),
                    )
                    .tab_icon(
                        Id::str("gallery/tabs/i-two"),
                        "Search",
                        ui_widgets::IconSource::glyph("search", ui_widgets::IconSet::Outlined),
                    )
                    .tab_icon(
                        Id::str("gallery/tabs/i-three"),
                        "Profile",
                        ui_widgets::IconSource::glyph("person", ui_widgets::IconSet::Outlined),
                    )
                    .view(cx),
            ),
    );
    root.into()
}

pub(crate) fn segmented(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/segmented");
    let segmented = cx.use_signal(Id::str("gallery/segmented/selected"), || 0_usize);
    let segment_report = segmented.clone();
    let segment_ids = [
        Id::str("gallery/segmented/day"),
        Id::str("gallery/segmented/week"),
        Id::str("gallery/segmented/month"),
    ];
    let segment_current = segment_ids[segmented.get().min(segment_ids.len() - 1)];

    root = root.child(
        column("gallery/tabs/segmented-col", "Segmented", dark)
            .child(caption("single select", dark))
            .child(
                Md3SegmentedButtonView::new(Id::str("gallery/segmented"), pack)
                    .segment(Id::str("gallery/segmented/day"), "Day")
                    .segment(Id::str("gallery/segmented/week"), "Week")
                    .segment(Id::str("gallery/segmented/month"), "Month")
                    .selected(vec![segment_current])
                    .on_select(move |id| {
                        if let Some(index) =
                            segment_ids.iter().position(|candidate| *candidate == id)
                        {
                            segment_report.set(index);
                        }
                    })
                    .view(cx),
            )
            .child(caption("with icons", dark))
            .child(
                Md3SegmentedButtonView::new(Id::str("gallery/segmented/icons"), pack)
                    .segment_icon(
                        Id::str("gallery/segmented/list"),
                        "List",
                        ui_widgets::IconSource::glyph("list", ui_widgets::IconSet::Outlined),
                    )
                    .segment_icon(
                        Id::str("gallery/segmented/grid"),
                        "Grid",
                        ui_widgets::IconSource::glyph("grid_view", ui_widgets::IconSet::Outlined),
                    )
                    .selected(vec![Id::str("gallery/segmented/grid")])
                    .view(cx),
            )
            .child(caption("disabled", dark))
            .child(
                Md3SegmentedButtonView::new(Id::str("gallery/segmented/disabled"), pack)
                    .segment(Id::str("gallery/segmented/a"), "One")
                    .segment(Id::str("gallery/segmented/b"), "Two")
                    .disabled(true)
                    .view(cx),
            ),
    );
    root.into()
}

pub(crate) fn fabs(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/fabs");

    let menu_open = cx.use_signal(Id::str("gallery/fab/menu-open"), || false);

    let mut md3_column = column("gallery/fabs/md3-col", "Material 3", dark)
        .child(caption("sizes and colours", dark));
    for (index, (size, colour, glyph)) in [
        (FabSize::Small, FabColor::PrimaryContainer, "add"),
        (FabSize::Base, FabColor::SecondaryContainer, "edit"),
        (FabSize::Large, FabColor::TertiaryContainer, "share"),
    ]
    .into_iter()
    .enumerate()
    {
        md3_column = md3_column.child(
            ui_core::div()
                .row()
                .gap(12.0)
                .cross_align(0.0)
                .cross_pos(0.5)
                .child(
                    Md3FabView::new(
                        Id::of(("gallery/fab", index)),
                        ui_widgets::IconSource::glyph(glyph, ui_widgets::IconSet::Outlined),
                        pack,
                    )
                    .size(size)
                    .color(colour)
                    .view(cx),
                )
                .child(
                    ui_core::text(format!("{:?}", colour))
                        .font_size(11.0)
                        .color(crate::pages::common::muted(dark)),
                ),
        );
    }
    md3_column = md3_column.child(caption("disabled", dark)).child(
        Md3FabView::new(
            Id::str("gallery/fab/disabled"),
            ui_widgets::IconSource::glyph("add", ui_widgets::IconSet::Outlined),
            pack,
        )
        .disabled(true)
        .view(cx),
    );

    let fab_menu_column = column("gallery/fabs/menu-col", "FAB menu", dark)
        .child(caption("open state lives in a signal", dark))
        .child(
            Md3FabMenuView::new(
                Id::str("gallery/fab/menu"),
                menu_open.clone(),
                FabMenuColour::Primary,
                ui_widgets::IconSource::glyph("close", ui_widgets::IconSet::Outlined),
                pack,
            )
            .item(
                Id::str("gallery/fab/menu/add"),
                "Add note",
                ui_widgets::IconSource::glyph("note_add", ui_widgets::IconSet::Outlined),
            )
            .item(
                Id::str("gallery/fab/menu/photo"),
                "Add photo",
                ui_widgets::IconSource::glyph("photo_camera", ui_widgets::IconSet::Outlined),
            )
            .item(
                Id::str("gallery/fab/menu/link"),
                "Add link",
                ui_widgets::IconSource::glyph("link", ui_widgets::IconSet::Outlined),
            )
            .view(cx),
        );

    let group_column = column("gallery/fabs/group-col", "Connected", dark)
        .child(caption("button group and split button", dark))
        .child(
            Md3ButtonGroupView::new(
                Id::str("gallery/button-group"),
                ButtonGroupConnectedSize::Medium,
                pack,
            )
            .member(Md3ButtonView::new(
                Id::str("gallery/button-group/one"),
                "Day",
                ButtonStyle::Outlined,
                ButtonSize::Medium,
                pack,
            ))
            .member(Md3ButtonView::new(
                Id::str("gallery/button-group/two"),
                "Week",
                ButtonStyle::Outlined,
                ButtonSize::Medium,
                pack,
            ))
            .member(Md3ButtonView::new(
                Id::str("gallery/button-group/three"),
                "Month",
                ButtonStyle::Outlined,
                ButtonSize::Medium,
                pack,
            ))
            .view(cx),
        )
        .child(
            Md3SplitButtonView::new(
                Id::str("gallery/split-button"),
                "Save",
                SplitButtonSize::Medium,
                pack,
            )
            .leading(ui_widgets::IconSource::glyph(
                "save",
                ui_widgets::IconSet::Outlined,
            ))
            .view(cx),
        )
        .child(
            Md3SplitButtonView::new(
                Id::str("gallery/split-button/selected"),
                "Bookmarked",
                SplitButtonSize::Medium,
                pack,
            )
            .selected(true)
            .view(cx),
        );

    root = root
        .child(md3_column)
        .child(fab_menu_column)
        .child(group_column);
    root.into()
}
