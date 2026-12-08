//! Selection controls and progress across the three kits.

use ui_core::input::handlers::EventKind;
use ui_core::view::View;
use ui_core::{Cx, Id, Interactive, ParentElement, Sense, Styled};
use ui_style::Style;
use ui_widgets_fluent::{
    CheckState as FluentCheckState, FluentCheckBoxView, FluentProgressBarView,
    FluentProgressRingView, FluentRadioView, FluentSliderView, FluentToggleSwitchView,
};
use ui_widgets_glass::{GlassProgress, GlassProgressParams, GlassSlider, GlassSwitch};
use ui_widgets_md3::spec::SliderSize;
use ui_widgets_md3::{
    CheckState, Md3CheckboxView, Md3ProgressView, Md3RadioView, Md3SliderView, Md3ToggleView,
};

use crate::pages::common::{caption, column, fluent_pack, glass_pack, page};

pub(crate) fn switches(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/switches");
    let fluent_pack = fluent_pack(pack);
    let glass_pack = glass_pack(pack);

    let md3 = cx.use_signal(Id::str("gallery/switch/md3"), || true);
    let fluent = cx.use_signal(Id::str("gallery/switch/fluent"), || true);
    let glass = cx.use_signal(Id::str("gallery/switch/glass"), || true);

    root = root
        .child(
            column("gallery/switch/md3-col", "Material 3", dark)
                .child(caption("with and without icon", dark))
                .child(
                    ui_core::div()
                        .row()
                        .gap(16.0)
                        .cross_align(0.0)
                        .cross_pos(0.5)
                        .child(
                            Md3ToggleView::new(Id::str("gallery/switch/md3-a"), md3.clone(), pack)
                                .view(cx),
                        )
                        .child(
                            Md3ToggleView::new(Id::str("gallery/switch/md3-b"), md3.clone(), pack)
                                .icon(true)
                                .view(cx),
                        ),
                )
                .child(caption("disabled", dark))
                .child(
                    Md3ToggleView::new(Id::str("gallery/switch/md3-d"), md3.clone(), pack)
                        .disabled(true)
                        .view(cx),
                ),
        )
        .child(
            column("gallery/switch/fluent-col", "Fluent", dark)
                .child(caption("label and states", dark))
                .child(
                    FluentToggleSwitchView::new(
                        Id::str("gallery/switch/fluent-a"),
                        fluent.clone(),
                        "Wi-Fi",
                        fluent_pack,
                    )
                    .view(cx),
                )
                .child(
                    FluentToggleSwitchView::new(
                        Id::str("gallery/switch/fluent-b"),
                        fluent.clone(),
                        "Bluetooth",
                        fluent_pack,
                    )
                    .view(cx),
                )
                .child(
                    FluentToggleSwitchView::new(
                        Id::str("gallery/switch/fluent-d"),
                        fluent.clone(),
                        "Disabled",
                        fluent_pack,
                    )
                    .disabled(true)
                    .view(cx),
                ),
        )
        .child(
            column("gallery/switch/glass-col", "Liquid Glass", dark)
                .child(caption("capsule switch", dark))
                .child(GlassSwitch::new(
                    Id::str("gallery/switch/glass-a"),
                    glass.clone(),
                    "Airplane Mode",
                    glass_pack,
                ))
                .child(GlassSwitch::new(
                    Id::str("gallery/switch/glass-b"),
                    glass.clone(),
                    "Low Power",
                    glass_pack,
                ))
                .child(
                    GlassSwitch::new(
                        Id::str("gallery/switch/glass-d"),
                        glass.clone(),
                        "Disabled",
                        glass_pack,
                    )
                    .disabled(true),
                ),
        );
    root.into()
}

pub(crate) fn checkboxes(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/checkboxes");
    let fluent_pack = fluent_pack(pack);

    let md3 = cx.use_signal(Id::str("gallery/check/md3"), || CheckState::On);
    let md3_mixed = cx.use_signal(Id::str("gallery/check/md3-mixed"), || CheckState::Mixed);
    let fluent = cx.use_signal(Id::str("gallery/check/fluent"), || {
        FluentCheckState::Checked
    });
    let fluent_three = cx.use_signal(Id::str("gallery/check/fluent-three"), || {
        FluentCheckState::Indeterminate
    });

    root = root
        .child(
            column("gallery/check/md3-col", "Material 3", dark)
                .child(caption("checked, mixed, disabled", dark))
                .child(
                    ui_core::div()
                        .row()
                        .gap(14.0)
                        .cross_align(0.0)
                        .cross_pos(0.5)
                        .child(
                            Md3CheckboxView::new(Id::str("gallery/check/md3-a"), md3.clone(), pack)
                                .view(cx),
                        )
                        .child(
                            Md3CheckboxView::new(
                                Id::str("gallery/check/md3-b"),
                                md3_mixed.clone(),
                                pack,
                            )
                            .view(cx),
                        )
                        .child(
                            Md3CheckboxView::new(Id::str("gallery/check/md3-d"), md3.clone(), pack)
                                .disabled(true)
                                .view(cx),
                        ),
                )
                .child(caption("error state", dark))
                .child(
                    Md3CheckboxView::new(Id::str("gallery/check/md3-e"), md3_mixed.clone(), pack)
                        .error(true)
                        .view(cx),
                ),
        )
        .child(
            column("gallery/check/fluent-col", "Fluent", dark)
                .child(caption("two and three state", dark))
                .child(
                    FluentCheckBoxView::new(
                        Id::str("gallery/check/fluent-a"),
                        "Sync automatically",
                        fluent.clone(),
                        fluent_pack,
                    )
                    .view(cx),
                )
                .child(
                    FluentCheckBoxView::new(
                        Id::str("gallery/check/fluent-b"),
                        "Select all",
                        fluent_three.clone(),
                        fluent_pack,
                    )
                    .three_state(true)
                    .view(cx),
                )
                .child(
                    FluentCheckBoxView::new(
                        Id::str("gallery/check/fluent-d"),
                        "Disabled",
                        fluent.clone(),
                        fluent_pack,
                    )
                    .disabled(true)
                    .view(cx),
                ),
        );
    root.into()
}

pub(crate) fn radios(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/radios");
    let fluent_pack = fluent_pack(pack);

    let md3 = [
        cx.use_signal(Id::str("gallery/radio/md3-0"), || true),
        cx.use_signal(Id::str("gallery/radio/md3-1"), || false),
        cx.use_signal(Id::str("gallery/radio/md3-2"), || false),
    ];
    let fluent = [
        cx.use_signal(Id::str("gallery/radio/fluent-0"), || true),
        cx.use_signal(Id::str("gallery/radio/fluent-1"), || false),
        cx.use_signal(Id::str("gallery/radio/fluent-2"), || false),
    ];

    let mut md3_column = column("gallery/radio/md3-col", "Material 3", dark)
        .child(caption("a group of three", dark));
    for (index, label) in ["Option A", "Option B", "Option C"].into_iter().enumerate() {
        let signals = md3.clone();
        let row = ui_core::div()
            .row()
            .gap(8.0)
            .cross_align(0.0)
            .cross_pos(0.5)
            .child(
                Md3RadioView::new(
                    Id::of(("gallery/radio/md3", index)),
                    signals[index].clone(),
                    pack,
                )
                .on_select(move || {
                    for (i, signal) in signals.iter().enumerate() {
                        signal.set(i == index);
                    }
                })
                .view(cx),
            )
            .child(
                ui_core::text(label)
                    .font_size(13.0)
                    .color(crate::pages::common::ink(dark)),
            );
        md3_column = md3_column.child(row);
    }
    md3_column = md3_column.child(caption("disabled", dark)).child(
        Md3RadioView::new(Id::str("gallery/radio/md3-d"), md3[0].clone(), pack)
            .disabled(true)
            .view(cx),
    );

    let mut fluent_column =
        column("gallery/radio/fluent-col", "Fluent", dark).child(caption("labelled options", dark));
    for (index, label) in ["Comfortable", "Compact", "Automatic"]
        .into_iter()
        .enumerate()
    {
        let signals = fluent.clone();
        let wrapper_signals = fluent.clone();
        fluent_column = fluent_column.child(
            ui_core::div()
                .row()
                .sense(Sense::CLICK)
                .on(EventKind::Click, move |_| {
                    for (i, signal) in wrapper_signals.iter().enumerate() {
                        signal.set(i == index);
                    }
                })
                .child(
                    FluentRadioView::new(
                        Id::of(("gallery/radio/fluent", index)),
                        label,
                        signals[index].clone(),
                        fluent_pack,
                    )
                    .view(cx),
                ),
        );
    }

    root = root.child(md3_column).child(fluent_column);
    root.into()
}

pub(crate) fn sliders(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/sliders");
    let fluent_pack = fluent_pack(pack);
    let glass_pack = glass_pack(pack);

    let md3 = cx.use_signal(Id::str("gallery/slider/md3"), || 0.4);
    let md3_ticked = cx.use_signal(Id::str("gallery/slider/md3-ticked"), || 0.6);
    let fluent = cx.use_signal(Id::str("gallery/slider/fluent"), || 0.35);
    let glass = cx.use_signal(Id::str("gallery/slider/glass"), || 0.55);
    let md3_read = md3.clone();
    let fluent_read = fluent.clone();
    let glass_read = glass.clone();

    root = root
        .child(
            column("gallery/slider/md3-col", "Material 3", dark)
                .child(caption(
                    &format!("base · {:.0}%", md3_read.get() * 100.0),
                    dark,
                ))
                .child(
                    Md3SliderView::new(
                        Id::str("gallery/slider/md3-a"),
                        md3.clone(),
                        300.0,
                        SliderSize::Base,
                        pack,
                    )
                    .view(cx),
                )
                .child(caption("ticked, stepped", dark))
                .child(
                    Md3SliderView::new(
                        Id::str("gallery/slider/md3-b"),
                        md3_ticked.clone(),
                        300.0,
                        SliderSize::XSmall,
                        pack,
                    )
                    .step(0.1)
                    .ticks(true)
                    .view(cx),
                )
                .child(caption("disabled", dark))
                .child(
                    Md3SliderView::new(
                        Id::str("gallery/slider/md3-d"),
                        md3.clone(),
                        300.0,
                        SliderSize::Base,
                        pack,
                    )
                    .disabled(true)
                    .view(cx),
                ),
        )
        .child(
            column("gallery/slider/fluent-col", "Fluent", dark)
                .child(caption(
                    &format!("volume · {:.0}%", fluent_read.get() * 100.0),
                    dark,
                ))
                .child(
                    FluentSliderView::new(
                        Id::str("gallery/slider/fluent-a"),
                        fluent.clone(),
                        "Volume",
                        fluent_pack,
                    )
                    .view(cx),
                )
                .child(caption("disabled", dark))
                .child(
                    FluentSliderView::new(
                        Id::str("gallery/slider/fluent-d"),
                        fluent.clone(),
                        "Disabled",
                        fluent_pack,
                    )
                    .disabled(true)
                    .view(cx),
                ),
        )
        .child(
            column("gallery/slider/glass-col", "Liquid Glass", dark)
                .child(caption(
                    &format!("brightness · {:.0}%", glass_read.get() * 100.0),
                    dark,
                ))
                .child(GlassSlider::new(
                    Id::str("gallery/slider/glass-a"),
                    glass.clone(),
                    "Brightness",
                    glass_pack,
                ))
                .child(
                    GlassSlider::new(
                        Id::str("gallery/slider/glass-d"),
                        glass.clone(),
                        "Disabled",
                        glass_pack,
                    )
                    .disabled(true),
                ),
        );
    root.into()
}

pub(crate) fn progress(dark: bool, pack: &Style, cx: &mut Cx<'_>) -> View {
    let mut root = page("gallery/progress");
    let fluent_pack = fluent_pack(pack);
    let glass_pack = glass_pack(pack);

    let md3 = cx.use_signal(Id::str("gallery/progress/md3"), || 0.62);
    let fluent = cx.use_signal(Id::str("gallery/progress/fluent"), || 0.45);
    let ring = cx.use_signal(Id::str("gallery/progress/ring"), || 0.7);

    root = root
        .child(
            column("gallery/progress/md3-col", "Material 3", dark)
                .child(caption("linear, wavy, indeterminate", dark))
                .child(
                    Md3ProgressView::linear(Id::str("gallery/progress/md3-linear"), 300.0, pack)
                        .value(md3.clone())
                        .view(cx),
                )
                .child(
                    Md3ProgressView::wavy(Id::str("gallery/progress/md3-wavy"), 300.0, pack)
                        .value(md3.clone())
                        .view(cx),
                )
                .child(
                    Md3ProgressView::linear(
                        Id::str("gallery/progress/md3-indeterminate"),
                        300.0,
                        pack,
                    )
                    .view(cx),
                )
                .child(caption("ring", dark))
                .child(
                    ui_core::div()
                        .row()
                        .gap(18.0)
                        .cross_align(0.0)
                        .cross_pos(0.5)
                        .child(
                            Md3ProgressView::ring(Id::str("gallery/progress/md3-ring"), 56.0, pack)
                                .value(ring.clone())
                                .view(cx),
                        )
                        .child(
                            Md3ProgressView::ring(
                                Id::str("gallery/progress/md3-ring-indeterminate"),
                                48.0,
                                pack,
                            )
                            .view(cx),
                        ),
                ),
        )
        .child(
            column("gallery/progress/fluent-col", "Fluent", dark)
                .child(caption("bar and ring", dark))
                .child(
                    FluentProgressBarView::new(
                        Id::str("gallery/progress/fluent-bar"),
                        fluent.clone(),
                        fluent_pack,
                    )
                    .view(cx),
                )
                .child(
                    FluentProgressBarView::new(
                        Id::str("gallery/progress/fluent-indeterminate"),
                        fluent.clone(),
                        fluent_pack,
                    )
                    .indeterminate(true)
                    .view(cx),
                )
                .child(
                    ui_core::div()
                        .row()
                        .gap(18.0)
                        .cross_align(0.0)
                        .cross_pos(0.5)
                        .child(
                            FluentProgressRingView::new(
                                Id::str("gallery/progress/fluent-ring"),
                                ring.clone(),
                                fluent_pack,
                            )
                            .view(cx),
                        )
                        .child(
                            FluentProgressRingView::new(
                                Id::str("gallery/progress/fluent-ring-busy"),
                                ring.clone(),
                                fluent_pack,
                            )
                            .indeterminate(true)
                            .size(40.0)
                            .view(cx),
                        ),
                ),
        )
        .child(
            column("gallery/progress/glass-col", "Liquid Glass", dark)
                .child(caption("ring and bar", dark))
                .child(
                    ui_core::div()
                        .row()
                        .gap(18.0)
                        .cross_align(0.0)
                        .cross_pos(0.5)
                        .child(GlassProgress::new(
                            GlassProgressParams::ring(
                                Id::str("gallery/progress/glass-ring"),
                                Some(ring.get()),
                            ),
                            glass_pack,
                        ))
                        .child(GlassProgress::new(
                            GlassProgressParams::ring(Id::str("gallery/progress/glass-spin"), None),
                            glass_pack,
                        )),
                )
                .child(GlassProgress::new(
                    GlassProgressParams::bar(
                        Id::str("gallery/progress/glass-bar"),
                        Some(fluent.get()),
                    ),
                    glass_pack,
                ))
                .child(GlassProgress::new(
                    GlassProgressParams::bar(Id::str("gallery/progress/glass-sweep"), None),
                    glass_pack,
                )),
        );
    root.into()
}
