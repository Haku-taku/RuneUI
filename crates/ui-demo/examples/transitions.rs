//! Retained enter/leave staging with a slower descendant.
//!
//! The outer panel leaves in 240 ms; the inner card takes 900 ms. Hide the
//! inner card first, then the outer panel: the outer stage finishes first and
//! remains as a paint-only shell until the inner leg lands.
//!
//! Run: `cargo run --release -p ui-demo --example transitions`

use ui_host::{
    Component, Cx, Interactive, Keyed, NodeElement, Options, ParentElement, Signal, Styled,
    TransitionClasses, View, WindowCx, css_file, launch,
};

const EN: &str = include_str!("../locales/en-US/transitions.ftl");
const ZH: &str = include_str!("../locales/zh-CN/transitions.ftl");

fn main() {
    let options = Options::new("Retained transitions")
        .size(920.0, 720.0)
        .min_size(620.0, 560.0)
        .fonts(["Noto Sans", "Noto Sans CJK SC", "Segoe UI"])
        .locales("en-US", &[("en-US", EN), ("zh-CN", ZH)])
        .stylesheet(css_file!("examples/transitions.css"));
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| Demo {
        outer: window.signal(true),
        inner: window.signal(true),
    }) {
        eprintln!("transitions: {error}");
        std::process::exit(1);
    }
}

#[derive(Clone, Component, PartialEq)]
struct Demo {
    outer: Signal<bool>,
    inner: Signal<bool>,
}

impl Component for Demo {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let outer = self.outer.get();
        let inner = self.inner.get();
        let hide_inner = self.inner.clone();
        let hide_outer = self.outer.clone();
        let reset_outer = self.outer.clone();
        let reset_inner = self.inner.clone();

        View::column()
            .fill()
            .class("page")
            .child(
                View::column()
                    .class("intro")
                    .child(View::text(cx.tr("transition-eyebrow")).class("eyebrow"))
                    .child(View::text(cx.tr("transition-title")).class("title"))
                    .child(View::text(cx.tr("transition-body")).class("body")),
            )
            .child(
                View::row()
                    .class("controls")
                    .child(
                        View::button(cx.tr("transition-hide-inner"))
                            .class("button")
                            .on_click(move || hide_inner.set(false)),
                    )
                    .child(
                        View::button(cx.tr("transition-hide-outer"))
                            .class("button")
                            .class("secondary")
                            .on_click(move || hide_outer.set(false)),
                    )
                    .child(
                        View::button(cx.tr("transition-reset"))
                            .class("button")
                            .class("ghost")
                            .on_click(move || {
                                reset_outer.set(true);
                                reset_inner.set(true);
                            }),
                    ),
            )
            .child(View::column().class("stage").child_if(outer, || {
                View::column()
                    .key(ui_host::Id::str("outer"))
                    .class("outer-panel")
                    .transition_classes(TransitionClasses::named("outer"))
                    .child(View::text(cx.tr("transition-outer-eyebrow")).class("eyebrow"))
                    .child(View::text(cx.tr("transition-outer-title")).class("panel-title"))
                    .child(View::text(cx.tr("transition-outer-body")).class("body"))
                    .child_if(inner, || {
                        View::column()
                            .key(ui_host::Id::str("inner"))
                            .class("inner-card")
                            .transition_classes(TransitionClasses::named("inner"))
                            .child(View::text(cx.tr("transition-inner-eyebrow")).class("eyebrow"))
                            .child(View::text(cx.tr("transition-inner-title")).class("card-title"))
                            .child(View::text(cx.tr("transition-inner-body")).class("body"))
                            .child(
                                View::row()
                                    .class("chips")
                                    .child(View::text("opacity").class("chip"))
                                    .child(View::text("transform").class("chip"))
                                    .child(View::text("shell").class("chip")),
                            )
                    })
            }))
            .child(
                View::column()
                    .class("note")
                    .child(View::text(cx.tr("transition-note-title")).class("note-title"))
                    .child(View::text(cx.tr("transition-note-body")).class("body"))
                    .child(View::text(cx.tr("transition-note-order")).class("caption")),
            )
    }
}
