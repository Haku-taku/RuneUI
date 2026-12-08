//! Remaining retained-only pages: combo boxes, info bars, steppers and toasts.

use ui_core::view::View;
use ui_core::{Cx, Id, ParentElement, Styled};
use ui_style::Style;
use ui_widgets_fluent::{ComboBoxItem, FluentComboBoxView, FluentInfoBarView, InfoBarSeverity};
use ui_widgets_glass::{GlassStepper, GlassToastKind, GlassToastPosition, GlassToastView};

use crate::pages::common::{caption, column, fluent_pack, glass_pack, page};

pub(crate) fn combo(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/combo");
    let fluent_pack = fluent_pack(pack);
    let selected = cx.use_signal(Id::str("gallery/combo/selected"), || Some(1_usize));
    let open = cx.use_signal(Id::str("gallery/combo/open"), || false);
    let disabled_selected =
        cx.use_signal(Id::str("gallery/combo/disabled-selected"), || Some(0_usize));
    let disabled_open = cx.use_signal(Id::str("gallery/combo/disabled-open"), || false);

    root = root.child(
        column("gallery/combo/col", "Fluent", dark)
            .child(caption("selection and open state live in signals", dark))
            .child(
                FluentComboBoxView::new(
                    Id::str("gallery/combo/a"),
                    vec![
                        ComboBoxItem::new(Id::str("gallery/combo/light"), "Light"),
                        ComboBoxItem::new(Id::str("gallery/combo/dark"), "Dark"),
                        ComboBoxItem::new(Id::str("gallery/combo/system"), "Use system setting"),
                    ],
                    selected.clone(),
                    open.clone(),
                    fluent_pack,
                )
                .header("Appearance")
                .placeholder("Choose a theme")
                .width(300.0)
                .view(cx),
            )
            .child(caption("disabled", dark))
            .child(
                FluentComboBoxView::new(
                    Id::str("gallery/combo/disabled"),
                    vec![
                        ComboBoxItem::new(Id::str("gallery/combo/one"), "One"),
                        ComboBoxItem::new(Id::str("gallery/combo/two"), "Two"),
                    ],
                    disabled_selected.clone(),
                    disabled_open.clone(),
                    fluent_pack,
                )
                .disabled(true)
                .width(300.0)
                .view(cx),
            ),
    );
    root.into()
}

pub(crate) fn info_bar(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/info-bar");
    let fluent_pack = fluent_pack(pack);
    let mut bars = column("gallery/infobar/col", "Fluent", dark)
        .width(560.0)
        .child(caption("four severities", dark));
    for (index, (severity, title)) in [
        (InfoBarSeverity::Informational, "Heads up"),
        (InfoBarSeverity::Success, "Saved"),
        (InfoBarSeverity::Warning, "Storage almost full"),
        (InfoBarSeverity::Error, "Upload failed"),
    ]
    .into_iter()
    .enumerate()
    {
        let open = cx.use_signal(Id::of(("gallery/infobar/open", index)), || true);
        let close = open.clone();
        bars = bars.child(
            FluentInfoBarView::new(
                Id::of(("gallery/infobar", index)),
                title,
                "This bar can be closed and leaves the layout when it is.",
                severity,
                open.clone(),
                fluent_pack,
            )
            .on_close(move || close.set(false))
            .view(cx),
        );
    }
    root = root.child(bars);
    root.into()
}

pub(crate) fn stepper(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/stepper");
    let glass_pack = glass_pack(pack);
    let value = cx.use_signal(Id::str("gallery/stepper/value"), || 4.0_f64);
    let disabled_value = cx.use_signal(Id::str("gallery/stepper/disabled-value"), || 2.0_f64);
    let readout = value.clone();

    root = root.child(
        column("gallery/stepper/col", "Liquid Glass", dark)
            .child(caption(
                &format!("value {:.0} · hold to repeat", readout.get()),
                dark,
            ))
            .child(
                GlassStepper::new(Id::str("gallery/stepper/a"), value.clone(), glass_pack)
                    .range(0.0, 10.0)
                    .step(1.0)
                    .plus_icon(ui_widgets::IconSource::glyph(
                        "add",
                        ui_widgets::IconSet::Outlined,
                    ))
                    .minus_icon(ui_widgets::IconSource::glyph(
                        "remove",
                        ui_widgets::IconSet::Outlined,
                    )),
            )
            .child(caption("wrapping", dark))
            .child(
                GlassStepper::new(
                    Id::str("gallery/stepper/wrap"),
                    cx.use_signal(Id::str("gallery/stepper/wrap-value"), || 9.0_f64),
                    glass_pack,
                )
                .range(0.0, 9.0)
                .wraps(true),
            )
            .child(caption("disabled", dark))
            .child(
                GlassStepper::new(
                    Id::str("gallery/stepper/disabled"),
                    disabled_value.clone(),
                    glass_pack,
                )
                .disabled(true),
            ),
    );
    root.into()
}

pub(crate) fn toast(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/toast");
    let glass_pack = glass_pack(pack);
    let mut column = column("gallery/toast/col", "Liquid Glass", dark)
        .width(460.0)
        .child(caption("success and error", dark));
    for (index, (kind, message)) in [
        (GlassToastKind::Success, "Changes saved"),
        (GlassToastKind::Error, "Could not connect"),
        (GlassToastKind::Warning, "Battery low"),
        (GlassToastKind::Info, "New version available"),
    ]
    .into_iter()
    .enumerate()
    {
        column = column.child(
            GlassToastView::new(Id::of(("gallery/toast", index)), message, glass_pack)
                .kind(kind)
                .position(GlassToastPosition::Center)
                .view(cx),
        );
    }
    root = root.child(column);
    root.into()
}
