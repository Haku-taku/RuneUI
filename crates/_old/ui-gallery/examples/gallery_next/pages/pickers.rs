//! Material 3 date and time inputs.

use ui_core::input::edit::TextEditor;
use ui_core::view::View;
use ui_core::{Cx, Id, ParentElement, Styled};
use ui_style::Style;
use ui_widgets_md3::{
    Date, DatePickerMode, DatePickerView, Md3DateInputView, Md3DatePickerView, Md3TimeInputView,
    Period,
};

use crate::pages::common::{caption, column, page};

pub(crate) fn date_picker(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/date-picker");
    let today = Date::new(2026, 12, 4).expect("a valid demo date");
    let value = cx.use_signal(Id::str("gallery/date/value"), || Some(today));
    let shown = cx.use_signal(Id::str("gallery/date/shown"), || today);
    let view = cx.use_signal(Id::str("gallery/date/view"), || DatePickerView::Days);
    let editor = cx.use_signal(Id::str("gallery/date/editor"), || {
        TextEditor::new("12/04/2026")
    });

    root = root
        .child(
            column("gallery/date/picker-col", "Date picker", dark)
                .width(380.0)
                .child(caption("docked, choosing 2026-12-04", dark))
                .child(
                    Md3DatePickerView::new(
                        Id::str("gallery/date/picker"),
                        value.clone(),
                        shown.clone(),
                        view.clone(),
                        today,
                        pack,
                    )
                    .mode(DatePickerMode::Docked)
                    .headline("Select a date")
                    .view(cx),
                ),
        )
        .child(
            column("gallery/date/input-col", "Date input", dark)
                .width(380.0)
                .child(caption("typed buffer plus calendar action", dark))
                .child(
                    Md3DateInputView::new(Id::str("gallery/date/input"), editor.clone(), pack)
                        .supporting("Start date")
                        .headline("December 4, 2026")
                        .label("Date")
                        .placeholder("MM/DD/YYYY")
                        .supporting_field("Format: month/day/year")
                        .cancel("Cancel")
                        .confirm("OK")
                        .view(cx),
                ),
        );
    root.into()
}

pub(crate) fn time_picker(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/time-picker");
    let hour = cx.use_signal(Id::str("gallery/time/hour"), || TextEditor::new("09"));
    let minute = cx.use_signal(Id::str("gallery/time/minute"), || TextEditor::new("30"));
    let period = cx.use_signal(Id::str("gallery/time/period"), || Period::Am);
    let disabled_hour = cx.use_signal(Id::str("gallery/time/disabled-hour"), || {
        TextEditor::new("12")
    });
    let disabled_minute = cx.use_signal(Id::str("gallery/time/disabled-minute"), || {
        TextEditor::new("00")
    });
    let disabled_period = cx.use_signal(Id::str("gallery/time/disabled-period"), || Period::Pm);

    root = root
        .child(
            column("gallery/time/col", "Time input", dark)
                .width(380.0)
                .child(caption("hours and minutes share one field", dark))
                .child(
                    Md3TimeInputView::new(
                        Id::str("gallery/time/input"),
                        hour.clone(),
                        minute.clone(),
                        period.clone(),
                        pack,
                    )
                    .title("Enter time")
                    .hour_label("Hour")
                    .minute_label("Minute")
                    .view(cx),
                ),
        )
        .child(
            column("gallery/time/disabled-col", "Disabled", dark)
                .width(380.0)
                .child(
                    Md3TimeInputView::new(
                        Id::str("gallery/time/disabled"),
                        disabled_hour.clone(),
                        disabled_minute.clone(),
                        disabled_period.clone(),
                        pack,
                    )
                    .disabled(true)
                    .view(cx),
                ),
        );
    root.into()
}
