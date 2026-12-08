//! App bars, navigation hosts, toolbars and carousels.

use ui_core::view::View;
use ui_core::{Cx, Id, ParentElement, Styled};
use ui_style::Style;
use ui_widgets_md3::{
    AppBarVariant, CarouselKind, DrawerMode, Md3AppBarView, Md3CarouselItemView, Md3CarouselView,
    Md3NavBarView, Md3NavDrawerView, Md3NavRailView, Md3ToolbarView, NavLabelBehavior,
    RailLabelType, RailVariant, ToolbarFab, ToolbarTheme, ToolbarVariant,
};

use crate::pages::common::{caption, column, page};

fn glyph(name: &'static str) -> ui_widgets::IconSource {
    ui_widgets::IconSource::glyph(name, ui_widgets::IconSet::Outlined)
}

pub(crate) fn app_bar(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/app-bar");
    let mut bars = column("gallery/app-bar/col", "Material 3", dark)
        .width(760.0)
        .child(caption("small", dark))
        .child(
            Md3AppBarView::new(
                Id::str("gallery/appbar/small"),
                "Inbox",
                AppBarVariant::Small,
                pack,
            )
            .leading_icon(glyph("menu"))
            .action(Id::str("gallery/appbar/search"), glyph("search"))
            .action(Id::str("gallery/appbar/more"), glyph("more_vert"))
            .width(720.0)
            .view(cx),
        )
        .child(caption("medium", dark))
        .child(
            Md3AppBarView::new(
                Id::str("gallery/appbar/medium"),
                "Library",
                AppBarVariant::Medium,
                pack,
            )
            .leading_icon(glyph("arrow_back"))
            .action(Id::str("gallery/appbar/filter"), glyph("filter_list"))
            .width(720.0)
            .view(cx),
        )
        .child(caption("large with subtitle", dark))
        .child(
            Md3AppBarView::new(
                Id::str("gallery/appbar/large"),
                "Photos",
                AppBarVariant::Large,
                pack,
            )
            .subtitle("Recent")
            .leading_icon(glyph("menu"))
            .action(Id::str("gallery/appbar/cast"), glyph("cast"))
            .width(720.0)
            .view(cx),
        )
        .child(caption("search variant", dark))
        .child(
            Md3AppBarView::new(
                Id::str("gallery/appbar/search-bar"),
                "Search",
                AppBarVariant::Search,
                pack,
            )
            .leading_icon(glyph("search"))
            .width(720.0)
            .view(cx),
        );
    bars = bars.child(caption(
        "Flexible variants interpolate between expanded and collapsed with `.collapsed(true)`.",
        dark,
    ));
    root = root.child(bars);
    root.into()
}

pub(crate) fn nav_bar(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/nav-bar");
    let selected = cx.use_signal(Id::str("gallery/navbar/selected"), || 0_usize);
    root = root.child(
        column("gallery/navbar/col", "Material 3", dark)
            .width(640.0)
            .child(caption("four destinations", dark))
            .child(
                Md3NavBarView::new(Id::str("gallery/navbar"), selected.clone(), pack)
                    .item(Id::str("gallery/navbar/home"), "Home", glyph("home"))
                    .item(Id::str("gallery/navbar/search"), "Search", glyph("search"))
                    .item(
                        Id::str("gallery/navbar/library"),
                        "Library",
                        glyph("library_books"),
                    )
                    .item(
                        Id::str("gallery/navbar/profile"),
                        "Profile",
                        glyph("person"),
                    )
                    .view(cx),
            )
            .child(caption("selected label only", dark))
            .child(
                Md3NavBarView::new(Id::str("gallery/navbar/labels"), selected.clone(), pack)
                    .item(Id::str("gallery/navbar/a"), "Home", glyph("home"))
                    .item(Id::str("gallery/navbar/b"), "Search", glyph("search"))
                    .item(
                        Id::str("gallery/navbar/c"),
                        "Library",
                        glyph("library_books"),
                    )
                    .label_behavior(NavLabelBehavior::OnlyShowSelected)
                    .view(cx),
            ),
    );
    root.into()
}

pub(crate) fn nav_rail(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/nav-rail");
    let classic = cx.use_signal(Id::str("gallery/navrail/classic"), || 0_usize);
    let expressive = cx.use_signal(Id::str("gallery/navrail/expressive"), || 1_usize);
    root = root
        .child(
            column("gallery/navrail/classic-col", "Classic rail", dark).child(
                Md3NavRailView::new(
                    Id::str("gallery/navrail/classic"),
                    classic.clone(),
                    RailVariant::Classic,
                    pack,
                )
                .item(Id::str("gallery/navrail/a"), "Home", glyph("home"))
                .item(Id::str("gallery/navrail/b"), "Search", glyph("search"))
                .item(
                    Id::str("gallery/navrail/c"),
                    "Library",
                    glyph("library_books"),
                )
                .label_type(RailLabelType::All)
                .view(cx),
            ),
        )
        .child(
            column("gallery/navrail/expressive-col", "Expressive rail", dark)
                .child(caption("collapsed", dark))
                .child(
                    Md3NavRailView::new(
                        Id::str("gallery/navrail/expressive"),
                        expressive.clone(),
                        RailVariant::Expressive { expanded: false },
                        pack,
                    )
                    .item(Id::str("gallery/navrail/e-a"), "Home", glyph("home"))
                    .item(Id::str("gallery/navrail/e-b"), "Search", glyph("search"))
                    .item(
                        Id::str("gallery/navrail/e-c"),
                        "Library",
                        glyph("library_books"),
                    )
                    .view(cx),
                ),
        );
    root.into()
}

pub(crate) fn nav_drawer(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/nav-drawer");
    let selected = cx.use_signal(Id::str("gallery/navdrawer/selected"), || {
        Some(Id::str("gallery/navdrawer/home"))
    });
    root = root.child(
        column("gallery/navdrawer/col", "Material 3", dark)
            .width(400.0)
            .child(caption("standard drawer", dark))
            .child(
                Md3NavDrawerView::new(
                    Id::str("gallery/navdrawer"),
                    selected.clone(),
                    DrawerMode::Standard,
                    pack,
                )
                .headline("Mail")
                .item(Id::str("gallery/navdrawer/home"), "Inbox", glyph("inbox"))
                .item(Id::str("gallery/navdrawer/star"), "Starred", glyph("star"))
                .item(Id::str("gallery/navdrawer/sent"), "Sent", glyph("send"))
                .headline("Labels")
                .item(Id::str("gallery/navdrawer/work"), "Work", glyph("label"))
                .text_item(Id::str("gallery/navdrawer/all"), "All mail")
                .view(cx),
            ),
    );
    root.into()
}

pub(crate) fn toolbar(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/toolbar");
    root = root.child(
        column("gallery/toolbar/col", "Material 3", dark)
            .width(720.0)
            .child(caption("docked", dark))
            .child(
                Md3ToolbarView::new(
                    Id::str("gallery/toolbar/docked"),
                    ToolbarVariant::Docked,
                    ToolbarTheme::Standard,
                    pack,
                )
                .action(Id::str("gallery/toolbar/bold"), glyph("format_bold"))
                .action(Id::str("gallery/toolbar/italic"), glyph("format_italic"))
                .selected_action(
                    Id::str("gallery/toolbar/underline"),
                    glyph("format_underlined"),
                )
                .action(Id::str("gallery/toolbar/link"), glyph("link"))
                .fab(ToolbarFab::new(
                    Id::str("gallery/toolbar/fab"),
                    glyph("add"),
                ))
                .view(cx),
            )
            .child(caption("floating vibrant", dark))
            .child(
                Md3ToolbarView::new(
                    Id::str("gallery/toolbar/floating"),
                    ToolbarVariant::Floating,
                    ToolbarTheme::Vibrant,
                    pack,
                )
                .action(Id::str("gallery/toolbar/undo"), glyph("undo"))
                .action(Id::str("gallery/toolbar/redo"), glyph("redo"))
                .selected_action(Id::str("gallery/toolbar/fav"), glyph("star"))
                .view(cx),
            ),
    );
    root.into()
}

pub(crate) fn carousel(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/carousel");
    let mut items = Vec::new();
    for index in 0..6 {
        items.push(
            Md3CarouselItemView::new(Id::of(("gallery/carousel/item", index))).child(
                ui_core::div()
                    .fill()
                    .grow()
                    .padding(ui_core::foundation::geom::Insets::all(14.0))
                    .gap(6.0)
                    .background(ui_core::foundation::geom::Color::from_rgba8(
                        40 + index as u8 * 12,
                        70 + index as u8 * 8,
                        110 + index as u8 * 6,
                        255,
                    ))
                    .radius(12.0)
                    .child(
                        ui_core::text(format!("Slide {}", index + 1))
                            .font_size(16.0)
                            .font_weight(ui_core::Weight::SEMIBOLD)
                            .color(ui_core::foundation::geom::Color::WHITE),
                    ),
            ),
        );
    }
    let mut carousel = Md3CarouselView::new(
        Id::str("gallery/carousel"),
        CarouselKind::MultiBrowse,
        720.0,
        220.0,
        260.0,
        pack,
    );
    for item in items {
        carousel = carousel.item(item);
    }
    root = root.child(
        column("gallery/carousel/col", "Material 3 carousel", dark)
            .width(760.0)
            .child(caption("multi-browse, press an item to centre it", dark))
            .child(carousel.view(cx)),
    );
    root.into()
}
