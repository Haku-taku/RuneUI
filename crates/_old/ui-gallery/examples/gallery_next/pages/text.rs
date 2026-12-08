//! Text fields and search bars across the three kits.

use ui_core::input::edit::TextEditor;
use ui_core::view::View;
use ui_core::{Cx, Id, ParentElement};
use ui_style::Style;
use ui_widgets_fluent::FluentTextBoxView;
use ui_widgets_glass::{GlassSearchBar, GlassTextField};
use ui_widgets_md3::{Md3SearchBarView, Md3TextFieldView, TextFieldVariant};

use crate::pages::common::{caption, column, fluent_pack, glass_pack, page};

pub(crate) fn text_fields(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/text-fields");
    let fluent_pack = fluent_pack(pack);
    let glass_pack = glass_pack(pack);

    let md3_filled = cx.use_signal(Id::str("gallery/text/md3-filled"), || {
        TextEditor::new("Filled field")
    });
    let md3_outlined = cx.use_signal(Id::str("gallery/text/md3-outlined"), || TextEditor::new(""));
    let md3_search = cx.use_signal(Id::str("gallery/text/md3-search"), || TextEditor::new(""));
    let fluent = cx.use_signal(Id::str("gallery/text/fluent"), || {
        TextEditor::new("Fluent text box")
    });
    let glass = cx.use_signal(Id::str("gallery/text/glass"), || {
        TextEditor::new("Liquid Glass field")
    });
    let glass_search = cx.use_signal(Id::str("gallery/text/glass-search"), || TextEditor::new(""));

    root = root
        .child(
            column("gallery/text/md3-col", "Material 3", dark)
                .child(caption("filled and outlined", dark))
                .child(
                    Md3TextFieldView::new(
                        Id::str("gallery/text/md3-a"),
                        TextFieldVariant::Filled,
                        md3_filled.clone(),
                        340.0,
                        pack,
                    )
                    .label("Name")
                    .supporting("Supporting text")
                    .view(cx),
                )
                .child(
                    Md3TextFieldView::new(
                        Id::str("gallery/text/md3-b"),
                        TextFieldVariant::Outlined,
                        md3_outlined.clone(),
                        340.0,
                        pack,
                    )
                    .label("Email")
                    .placeholder("you@example.com")
                    .leading(ui_widgets::IconSource::glyph(
                        "mail",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .view(cx),
                )
                .child(caption("search bar", dark))
                .child(
                    Md3SearchBarView::new(
                        Id::str("gallery/text/md3-search"),
                        md3_search.clone(),
                        340.0,
                        pack,
                    )
                    .hint("Search")
                    .leading(ui_widgets::IconSource::glyph(
                        "search",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .view(cx),
                ),
        )
        .child(
            column("gallery/text/fluent-col", "Fluent", dark)
                .child(caption("text box with header", dark))
                .child(
                    FluentTextBoxView::new(
                        Id::str("gallery/text/fluent-a"),
                        fluent.clone(),
                        fluent_pack,
                    )
                    .header("Display name")
                    .placeholder("Type a name")
                    .view(cx),
                )
                .child(caption("disabled", dark))
                .child(
                    FluentTextBoxView::new(
                        Id::str("gallery/text/fluent-d"),
                        fluent.clone(),
                        fluent_pack,
                    )
                    .header("Disabled")
                    .placeholder("Not editable")
                    .disabled(true)
                    .view(cx),
                ),
        )
        .child(
            column("gallery/text/glass-col", "Liquid Glass", dark)
                .child(caption("field and search", dark))
                .child(
                    GlassTextField::new(
                        Id::str("gallery/text/glass-a"),
                        glass.clone(),
                        340.0,
                        glass_pack,
                    )
                    .placeholder("Search or enter text")
                    .leading(ui_widgets::IconSource::glyph(
                        "search",
                        ui_widgets::IconSet::Outlined,
                    )),
                )
                .child(
                    GlassSearchBar::new(
                        Id::str("gallery/text/glass-search"),
                        glass_search.clone(),
                        340.0,
                        glass_pack,
                    )
                    .cancel(true),
                ),
        );
    root.into()
}
