//! Reference: Themesberg Neumorphism UI, commit d17658d0fea92c140b508088f1fca8a50afdd7c4.
//! Run: cargo run --release -p ui-demo --example neumorphism

use ui_host::{
    Component, Cx, Interactive, NodeElement, Options, ParentElement, Signal, StyleEnv, Styled,
    View, WindowCx, css_file, launch,
};

const EN: &str = include_str!("../locales/en-US/neumorphism.ftl");
const ZH: &str = include_str!("../locales/zh-CN/neumorphism.ftl");

fn main() {
    let options = Options::new("Neumorphism / box-shadow")
        .size(800.0, 760.0)
        .min_size(700.0, 700.0)
        .fonts(["Noto Sans", "Noto Sans CJK SC"])
        .locales("en-US", &[("en-US", EN), ("zh-CN", ZH)])
        .stylesheet(StyleEnv::new().sheet(css_file!("examples/neumorphism.css")));
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| Demo {
        flattened: window.signal(false),
    }) {
        eprintln!("neumorphism: {error}");
    }
}

#[derive(Clone, Component, PartialEq)]
struct Demo {
    flattened: Signal<bool>,
}

impl Component for Demo {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let flattened = self.flattened.get();
        let toggle = self.flattened.clone();
        View::column()
            .fill()
            .class("canvas")
            .child(View::text(cx.tr("neu-eyebrow")).class("eyebrow"))
            .child(
                View::column()
                    .class("card")
                    .class(if flattened { "flat" } else { "raised" })
                    .child(View::text(cx.tr("neu-title")).class("title"))
                    .child(View::text(cx.tr("neu-description")).class("body"))
                    .child(
                        View::column()
                            .class("well")
                            .child(View::text(cx.tr("neu-well-title")).class("label"))
                            .child(View::text(cx.tr("neu-well-body")).class("body")),
                    )
                    .child(
                        View::row()
                            .gap(20.0)
                            .child(
                                View::column()
                                    .class("sample")
                                    .class("light")
                                    .child(View::text(cx.tr("neu-raised")).class("label")),
                            )
                            .child(
                                View::column()
                                    .class("sample")
                                    .class("recessed")
                                    .child(View::text(cx.tr("neu-inset")).class("label")),
                            ),
                    )
                    .child(
                        View::button(cx.tr(if flattened {
                            "neu-restore"
                        } else {
                            "neu-flatten"
                        }))
                        .class("action")
                        .on_click(move || toggle.set(!flattened)),
                    )
                    .child(View::text(cx.tr("neu-interaction")).class("caption")),
            )
            .child(View::text(cx.tr("neu-reference")).class("reference"))
    }
}
