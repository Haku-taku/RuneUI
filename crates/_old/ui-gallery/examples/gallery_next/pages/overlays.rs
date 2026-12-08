//! Modal surfaces: dialogs, menus, snackbars, sheets and tooltips.

use ui_core::view::View;
use ui_core::{Cx, ElementRef, Id, NodeElement, ParentElement, Signal, Styled};
use ui_style::Style;
use ui_widgets_fluent::{
    FluentButtonView, FluentContentDialogView, FluentMenuFlyoutView, MenuFlyoutEntry,
    MenuFlyoutItem,
};
use ui_widgets_glass::{
    GlassButton, GlassButtonParams, GlassDialogAction, GlassDialogView, GlassMenuEntry,
    GlassMenuView, GlassModalSheetView,
};
use ui_widgets_md3::{
    ButtonSize, ButtonStyle, Md3BottomSheetView, Md3ButtonView, Md3DialogView, Md3MenuItem,
    Md3MenuView, Md3SideSheetView, Md3SnackbarView, Md3ToolTipView, SheetEdge,
};

use crate::pages::common::{caption, column, fluent_pack, glass_pack, page};

fn md3_button(
    id: Id,
    label: &'static str,
    open: &Signal<bool>,
    pack: &Style,
    cx: &mut Cx<'_>,
) -> View {
    let target = open.clone();
    Md3ButtonView::new(id, label, ButtonStyle::Filled, ButtonSize::Base, pack)
        .on_click(move || target.set(true))
        .view(cx)
}

fn fluent_button(
    id: Id,
    label: &'static str,
    open: &Signal<bool>,
    pack: &Style,
    cx: &mut Cx<'_>,
) -> View {
    let target = open.clone();
    FluentButtonView::new(id, label, pack)
        .on_click(move || target.set(true))
        .view(cx)
}

fn glass_button(id: Id, label: &'static str, open: &Signal<bool>, pack: &Style) -> GlassButton {
    let target = open.clone();
    GlassButton::new_view(GlassButtonParams::labelled(id, None, label), pack)
        .on_click(move || target.set(true))
}

pub(crate) fn dialogs(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/dialogs");
    let fluent_pack = fluent_pack(pack);
    let glass_pack = glass_pack(pack);
    let md3_open = cx.use_signal(Id::str("gallery/dialogs/md3"), || false);
    let fluent_open = cx.use_signal(Id::str("gallery/dialogs/fluent"), || false);
    let glass_open = cx.use_signal(Id::str("gallery/dialogs/glass"), || false);

    root = root
        .child(
            column("gallery/dialogs/md3-col", "Material 3", dark)
                .child(caption("dialog with actions", dark))
                .child(md3_button(
                    Id::str("gallery/dialogs/md3-open"),
                    "Show dialog",
                    &md3_open,
                    pack,
                    cx,
                )),
        )
        .child(
            column("gallery/dialogs/fluent-col", "Fluent", dark)
                .child(caption("content dialog", dark))
                .child(fluent_button(
                    Id::str("gallery/dialogs/fluent-open"),
                    "Show dialog",
                    &fluent_open,
                    fluent_pack,
                    cx,
                )),
        )
        .child(
            column("gallery/dialogs/glass-col", "Liquid Glass", dark)
                .child(caption("alert with destructive action", dark))
                .child(glass_button(
                    Id::str("gallery/dialogs/glass-open"),
                    "Show dialog",
                    &glass_open,
                    glass_pack,
                )),
        );

    if md3_open.get() {
        let dismiss = md3_open.clone();
        let close = md3_open.clone();
        root = root.child(
            Md3DialogView::new(Id::str("gallery/dialogs/md3-dialog"), pack)
                .icon(ui_widgets::IconSource::glyph(
                    "info",
                    ui_widgets::IconSet::Outlined,
                ))
                .title("Discard draft?")
                .body("This draft will be removed from this device.")
                .action(Id::str("gallery/dialogs/cancel"), "Cancel")
                .action(Id::str("gallery/dialogs/discard"), "Discard")
                .on_action(move |_| close.set(false))
                .on_dismiss(move || dismiss.set(false))
                .view(cx),
        );
    }
    if fluent_open.get() {
        let dismiss = fluent_open.clone();
        let close = fluent_open.clone();
        root = root.child(
            FluentContentDialogView::new(
                Id::str("gallery/dialogs/fluent-dialog"),
                "Delete this file?",
                "The file will be moved to the Recycle Bin.",
                fluent_pack,
            )
            .primary("Delete")
            .close("Cancel")
            .on_action(move |_| close.set(false))
            .on_dismiss(move || dismiss.set(false))
            .view(cx),
        );
    }
    if glass_open.get() {
        let dismiss = glass_open.clone();
        let close = glass_open.clone();
        root = root.child(
            GlassDialogView::new(
                Id::str("gallery/dialogs/glass-dialog"),
                "Remove tag?",
                "The tag will be removed from this item.",
                vec![
                    GlassDialogAction::new(Id::str("gallery/dialogs/glass-cancel"), "Cancel"),
                    GlassDialogAction::new(Id::str("gallery/dialogs/glass-remove"), "Remove")
                        .destructive(),
                ],
                glass_pack,
            )
            .dismissible(true)
            .on_action(move |_| close.set(false))
            .on_dismiss(move || dismiss.set(false))
            .view(cx),
        );
    }
    root.into()
}

pub(crate) fn menus(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/menus");
    let fluent_pack = fluent_pack(pack);
    let glass_pack = glass_pack(pack);
    let fluent_anchor = cx
        .use_signal(Id::str("gallery/menus/fluent-anchor"), ElementRef::new)
        .get();
    let glass_anchor = cx
        .use_signal(Id::str("gallery/menus/glass-anchor"), ElementRef::new)
        .get();
    let fluent_open = cx.use_signal(Id::str("gallery/menus/fluent-open"), || false);
    let glass_open = cx.use_signal(Id::str("gallery/menus/glass-open"), || false);

    let menu = Md3MenuView::new(Id::str("gallery/menus/md3"), pack)
        .section("File")
        .item(
            Md3MenuItem::new(Id::str("gallery/menus/new"), "New window")
                .leading(ui_widgets::IconSource::glyph(
                    "open_in_new",
                    ui_widgets::IconSet::Outlined,
                ))
                .shortcut("Ctrl+N"),
        )
        .item(
            Md3MenuItem::new(Id::str("gallery/menus/open"), "Open…")
                .leading(ui_widgets::IconSource::glyph(
                    "folder_open",
                    ui_widgets::IconSet::Outlined,
                ))
                .shortcut("Ctrl+O"),
        )
        .divider()
        .item(
            Md3MenuItem::new(Id::str("gallery/menus/disabled"), "Share")
                .leading(ui_widgets::IconSource::glyph(
                    "share",
                    ui_widgets::IconSet::Outlined,
                ))
                .disabled(true),
        );

    let fluent_toggle = fluent_open.clone();
    let fluent_wrapper = ui_core::div().bind(&fluent_anchor).child(
        FluentButtonView::new(
            Id::str("gallery/menus/fluent-trigger"),
            "Fluent menu",
            fluent_pack,
        )
        .on_click(move || fluent_toggle.set(!fluent_toggle.get()))
        .view(cx),
    );
    let glass_toggle = glass_open.clone();
    let glass_wrapper = ui_core::div().bind(&glass_anchor).child(
        GlassButton::new_view(
            GlassButtonParams::labelled(Id::str("gallery/menus/glass-trigger"), None, "Glass menu"),
            glass_pack,
        )
        .on_click(move || glass_toggle.set(!glass_toggle.get())),
    );

    root = root
        .child(
            column("gallery/menus/md3-col", "Material 3", dark)
                .child(caption("inline menu surface", dark))
                .child(menu.view(cx)),
        )
        .child(
            column("gallery/menus/fluent-col", "Fluent", dark)
                .child(caption("flyout anchored to a button", dark))
                .child(fluent_wrapper)
                .child(
                    FluentMenuFlyoutView::new(
                        Id::str("gallery/menus/fluent"),
                        fluent_anchor.clone(),
                        vec![
                            MenuFlyoutEntry::Item(
                                MenuFlyoutItem::new(Id::str("gallery/menus/f-new"), "New").icon(
                                    ui_widgets::IconSource::glyph(
                                        "add",
                                        ui_widgets::IconSet::Outlined,
                                    ),
                                ),
                            ),
                            MenuFlyoutEntry::Item(MenuFlyoutItem::new(
                                Id::str("gallery/menus/f-open"),
                                "Open",
                            )),
                            MenuFlyoutEntry::Separator,
                            MenuFlyoutEntry::Item(MenuFlyoutItem::new(
                                Id::str("gallery/menus/f-delete"),
                                "Delete",
                            )),
                        ],
                        fluent_open.clone(),
                        fluent_pack,
                    )
                    .view(cx),
                ),
        )
        .child(
            column("gallery/menus/glass-col", "Liquid Glass", dark)
                .child(caption("context menu", dark))
                .child(glass_wrapper)
                .child(
                    GlassMenuView::new(
                        Id::str("gallery/menus/glass"),
                        glass_anchor.clone(),
                        vec![
                            GlassMenuEntry::item(Id::str("gallery/menus/g-copy"), "Copy"),
                            GlassMenuEntry::item(Id::str("gallery/menus/g-paste"), "Paste"),
                            GlassMenuEntry::divider(Id::str("gallery/menus/g-div")),
                            GlassMenuEntry::item(Id::str("gallery/menus/g-delete"), "Delete")
                                .destructive(),
                        ],
                        glass_pack,
                    )
                    .open(glass_open.get())
                    .on_dismiss({
                        let open = glass_open.clone();
                        move || open.set(false)
                    })
                    .view(cx),
                ),
        );
    root.into()
}

pub(crate) fn snackbar(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/snackbar");
    let visible = cx.use_signal(Id::str("gallery/snackbar/visible"), || true);
    let show = visible.clone();
    let hide = visible.clone();

    root = root.child(
        column("gallery/snackbar/col", "Material 3", dark)
            .child(caption("overlay snackbar with one action", dark))
            .child(
                Md3ButtonView::new(
                    Id::str("gallery/snackbar/show"),
                    "Show snackbar",
                    ButtonStyle::Filled,
                    ButtonSize::Base,
                    pack,
                )
                .on_click(move || show.set(true))
                .view(cx),
            )
            .child(
                Md3SnackbarView::new(
                    Id::str("gallery/snackbar/bar"),
                    "Message archived",
                    520.0,
                    visible.clone(),
                    pack,
                )
                .action("Undo")
                .floating(true)
                .overlay(24.0)
                .on_action(move || hide.set(false))
                .view(cx),
            ),
    );
    root.into()
}

pub(crate) fn sheets(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/sheets");
    let glass_pack = glass_pack(pack);
    let bottom = cx.use_signal(Id::str("gallery/sheets/bottom"), || false);
    let side = cx.use_signal(Id::str("gallery/sheets/side"), || false);
    let glass = cx.use_signal(Id::str("gallery/sheets/glass"), || false);

    root = root
        .child(
            column("gallery/sheets/md3-col", "Material 3", dark)
                .child(caption("bottom and side sheets", dark))
                .child(md3_button(
                    Id::str("gallery/sheets/bottom-open"),
                    "Open bottom sheet",
                    &bottom,
                    pack,
                    cx,
                ))
                .child(md3_button(
                    Id::str("gallery/sheets/side-open"),
                    "Open side sheet",
                    &side,
                    pack,
                    cx,
                )),
        )
        .child(
            column("gallery/sheets/glass-col", "Liquid Glass", dark)
                .child(caption("modal sheet with detents", dark))
                .child(glass_button(
                    Id::str("gallery/sheets/glass-open"),
                    "Open sheet",
                    &glass,
                    glass_pack,
                )),
        );

    if bottom.get() {
        let dismiss = bottom.clone();
        root = root.child(
            Md3BottomSheetView::new(Id::str("gallery/sheets/bottom-sheet"), bottom.clone(), pack)
                .padding(ui_core::foundation::geom::Insets::all(24.0))
                .child(
                    ui_core::text("Bottom sheet")
                        .font_size(18.0)
                        .font_weight(ui_core::Weight::SEMIBOLD)
                        .color(crate::pages::common::ink(dark)),
                )
                .child(
                    ui_core::text("Drag down, press the scrim or press Escape to dismiss.")
                        .font_size(13.0)
                        .color(crate::pages::common::muted(dark)),
                )
                .on_dismiss(move || dismiss.set(false))
                .view(cx),
        );
    }
    if side.get() {
        let dismiss = side.clone();
        root = root.child(
            Md3SideSheetView::new(
                Id::str("gallery/sheets/side-sheet"),
                SheetEdge::End,
                side.clone(),
                pack,
            )
            .headline("Filters")
            .child(
                ui_core::text("Side sheet content")
                    .font_size(14.0)
                    .color(crate::pages::common::ink(dark)),
            )
            .action(Id::str("gallery/sheets/apply"), "Apply")
            .on_dismiss(move || dismiss.set(false))
            .view(cx),
        );
    }
    if glass.get() {
        let dismiss = glass.clone();
        root = root.child(
            GlassModalSheetView::new(Id::str("gallery/sheets/glass-sheet"), glass_pack)
                .padding(ui_core::foundation::geom::Insets::all(20.0))
                .child(
                    ui_core::text("Modal sheet")
                        .font_size(18.0)
                        .font_weight(ui_core::Weight::SEMIBOLD)
                        .color(crate::pages::common::ink(dark)),
                )
                .child(
                    ui_core::text("Half and full detents; drag the handle to move between them.")
                        .font_size(13.0)
                        .color(crate::pages::common::muted(dark)),
                )
                .on_dismiss(move || dismiss.set(false))
                .view(cx),
        );
    }
    root.into()
}

pub(crate) fn tooltips(dark: bool, pack: &Style, _cx: &mut Cx<'_>) -> View {
    page("gallery/tooltips")
        .child(
            column("gallery/tooltips/md3-col", "Material 3", dark)
                .child(caption("anchored above the button", dark))
                .child(TooltipTarget {
                    fluent: false,
                    pack: pack.clone(),
                }),
        )
        .child(
            column("gallery/tooltips/fluent-col", "Fluent", dark)
                .child(caption("tooltip with an accelerated edge", dark))
                .child(TooltipTarget {
                    fluent: true,
                    pack: fluent_pack(pack).clone(),
                }),
        )
        .child(
            column("gallery/tooltips/note-col", "Notes", dark).child(caption(
                "Hover either target or focus it with Tab. Each tooltip opens independently; Escape dismisses it until the next activation.",
                dark,
            )),
        )
        .into()
}

#[derive(Clone, PartialEq, ui_host::Component)]
struct TooltipTarget {
    fluent: bool,
    pack: Style,
}

impl ui_core::Component for TooltipTarget {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let anchor = cx.use_signal(Id::str("anchor"), ElementRef::new).get();
        let active = cx.hovered_in_component() || cx.focused_in_component();
        let id = if self.fluent {
            Id::str("gallery/tooltips/fluent")
        } else {
            Id::str("gallery/tooltips/md3")
        };
        let trigger = if self.fluent {
            FluentButtonView::new(id.with("button"), "Hover target", &self.pack).view(cx)
        } else {
            Md3ButtonView::new(
                id.with("button"),
                "Hover target",
                ButtonStyle::Tonal,
                ButtonSize::Base,
                &self.pack,
            )
            .view(cx)
        };
        ui_core::div()
            .child(ui_core::div().bind(&anchor).child(trigger))
            .child_if(active, || TooltipBubble {
                fluent: self.fluent,
                anchor,
                pack: self.pack.clone(),
            })
    }
}

#[derive(Clone, PartialEq, ui_host::Component)]
struct TooltipBubble {
    fluent: bool,
    anchor: ElementRef,
    pack: Style,
}

impl ui_core::Component for TooltipBubble {
    fn on_mount(&self, cx: &mut Cx<'_>) {
        let open = cx.use_signal(Id::str("open"), || true);
        if !open.peek() {
            open.set(true);
        }
    }

    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let open = cx.use_signal(Id::str("open"), || true);
        if self.fluent {
            ui_widgets_fluent::FluentToolTipView::new(
                Id::str("gallery/tooltips/fluent"),
                "Fluent tooltip",
                self.anchor.clone(),
                open,
                &self.pack,
            )
            .view(cx)
        } else {
            Md3ToolTipView::new(
                Id::str("gallery/tooltips/md3"),
                "Plain tooltip",
                self.anchor.clone(),
                open,
                &self.pack,
            )
            .hint("Supporting hint")
            .view(cx)
        }
    }
}
