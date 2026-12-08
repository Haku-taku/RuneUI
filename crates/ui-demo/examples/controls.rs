//! A small acceptance page for the retained control layer.
//!
//! It is deliberately not a design-system gallery: every appearance comes from the
//! stylesheet, and every control is the concrete type an application would use.
//!
//! Run: `cargo run -p ui-demo --example controls`

use ui_core::layout::{AxisSize, Grow, Len, LenInsets, SizeClass};
use ui_core::view::Role;
use ui_core::{
    Component, Cx, Id, Insets, NodeElement, ParentElement, Signal, Styled, View, Weight,
};
use ui_host::{Options, WindowCx, css_file, launch};
use ui_widgets::control::{
    Button, ButtonVariant, CheckState, Checkbox, Icon, IconSet, Pressable, Scroll, Scrollbar,
    ScrollbarConf, Slider, Switch,
};

fn main() {
    let styles = ui_css::StyleEnv::new()
        .sheet(ui_widgets::control::style::sheet())
        .sheet(css_file!("examples/controls.css"));
    let options = Options::new("Retained controls")
        .size(880.0, 700.0)
        .min_size(640.0, 480.0)
        .stylesheet(styles);
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| Controls {
        clicks: window.signal(0_u32),
        presses: window.signal(0_u32),
        checked: window.signal(CheckState::Unchecked),
        switched: window.signal(true),
        volume: window.signal(42.0_f32),
    }) {
        eprintln!("controls: {error}");
        std::process::exit(1);
    }
}

#[derive(PartialEq, ui_host::Component)]
struct Controls {
    clicks: Signal<u32>,
    presses: Signal<u32>,
    checked: Signal<CheckState>,
    switched: Signal<bool>,
    volume: Signal<f32>,
}

impl Component for Controls {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let count = self.clicks.clone();
        let shown = self.clicks.clone();
        let presses = self.presses.clone();
        let press_count = self.presses.clone();
        let checked_value = self.checked.clone();
        let switched_value = self.switched.clone();
        let volume_value = self.volume.clone();
        View::column()
            .class("page")
            .class(ui_widgets::control::style::ROOT_CLASS)
            .padding(Insets::all(24.0))
            .gap(18.0)
            .child(
                View::text("Retained controls")
                    .font_size(26.0)
                    .font_weight(Weight::BOLD),
            )
            .child(
                View::text(
                    "Button, pressable, checkbox, switch, slider, icon, bounded text and an \
                     engine-owned scroll container, all built from View.",
                )
                .font_size(14.0)
                .class("muted")
                .max_width(620.0),
            )
            .child(
                View::row()
                    .class("card")
                    .padding(16.0)
                    .gap(10.0)
                    .child(Button::new("Filled").variant(ButtonVariant::Filled))
                    .child(Button::new("Tonal").variant(ButtonVariant::Tonal))
                    .child(Button::new("Outlined").variant(ButtonVariant::Outlined))
                    .child(Button::new("Ghost").variant(ButtonVariant::Ghost))
                    .child(Button::new("Disabled").disabled(true))
                    .child(
                        Button::new("Click me")
                            .leading(Icon::glyph("add", IconSet::Outlined).size(18.0))
                            .on_click(move || count.update(|value| *value += 1)),
                    )
                    .child(View::reactive(move |_cx| {
                        View::text(shown.get().to_string())
                            .font_size(12.0)
                            .class("badge")
                            .role(Role::STATUS)
                    }))
                    .child(
                        View::stack()
                            .class("badge-host")
                            .relative()
                            .child(
                                View::row()
                                    .class("badge")
                                    .child(View::text("9+").font_size(12.0).class("badge-text")),
                            )
                            .child(
                                View::row()
                                    .class("dot")
                                    .absolute()
                                    .width(8.0)
                                    .height(8.0)
                                    .inset(LenInsets {
                                        left: Len::Px(42.0),
                                        top: Len::Px(4.0),
                                        ..LenInsets::AUTO
                                    }),
                            ),
                    ),
            )
            .child(
                View::column()
                    .class("card")
                    .padding(16.0)
                    .gap(8.0)
                    .child(
                        View::text("Pressable")
                            .font_size(16.0)
                            .font_weight(Weight::BOLD),
                    )
                    .child(
                        View::row()
                            .gap(10.0)
                            .child(
                                Pressable::new()
                                    .class("press-row")
                                    .child(View::text("Retry").font_size(13.0))
                                    .on_click(move || presses.update(|value| *value += 1)),
                            )
                            .child(
                                Pressable::new()
                                    .class("press-row")
                                    .disabled(true)
                                    .child(View::text("Unavailable").font_size(13.0)),
                            )
                            .child(View::reactive(move |_cx| {
                                View::text(press_count.get().to_string())
                                    .font_size(13.0)
                                    .class("muted")
                            })),
                    ),
            )
            .child(
                View::row()
                    .class("card")
                    .padding(16.0)
                    .gap(18.0)
                    .child(
                        Checkbox::new(self.checked.clone())
                            .child(View::text("Remember this choice").font_size(13.0)),
                    )
                    .child(Switch::new(self.switched.clone()))
                    .child(
                        View::column()
                            .gap(4.0)
                            .width(220.0)
                            .child(View::text("Volume").font_size(12.0).class("muted"))
                            .child(Slider::new(self.volume.clone()).width(220.0)),
                    )
                    .child(View::reactive(move |_cx| {
                        View::text(format!(
                            "{} / {} / {:.0}",
                            match checked_value.get() {
                                CheckState::Unchecked => "unchecked",
                                CheckState::Checked => "checked",
                                CheckState::Indeterminate => "mixed",
                            },
                            if switched_value.get() { "on" } else { "off" },
                            volume_value.get()
                        ))
                        .font_size(12.0)
                        .class("muted")
                    })),
            )
            .child(
                View::column()
                    .class("card")
                    .padding(16.0)
                    .gap(8.0)
                    .child(
                        View::text("Scroll")
                            .font_size(16.0)
                            .font_weight(Weight::BOLD),
                    )
                    .child(
                        // The bar is an overlay beside the scroller, not a child of it:
                        // a scroll container translates every child by its offset, so a
                        // bar placed inside would scroll away with the content.
                        View::stack()
                            .relative()
                            .size(SizeClass {
                                width: AxisSize::fill(0.0, 0.0),
                                height: AxisSize::fixed(220.0),
                                grow_x: Grow::No,
                                grow_y: Grow::No,
                            })
                            .child(
                                Scroll::vertical()
                                    .class("scroll-demo")
                                    .node_id(Id::str("controls-scroll"))
                                    .size(SizeClass {
                                        width: AxisSize::fill(0.0, 0.0),
                                        height: AxisSize::fixed(220.0),
                                        grow_x: Grow::No,
                                        grow_y: Grow::No,
                                    })
                                    .child(View::column().gap(6.0).children((0..40).map(|row| {
                                        View::row().class("row").padding(Insets::all(8.0)).child(
                                            View::text(format!("Row {row}"))
                                                .font_size(13.0)
                                                .class("muted"),
                                        )
                                    }))),
                            )
                            .child(
                                Scrollbar::vertical(Id::str("controls-scroll"))
                                    .conf(ScrollbarConf::always().thumb_min(24.0)),
                            ),
                    ),
            )
    }
}
