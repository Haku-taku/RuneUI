use ui_core::tree::element::{div, text};
use ui_core::view::{Component, View};
use ui_core::{Cx, NodeElement, ParentElement, Signal};
use ui_host::{Options, StyleEnv, WindowCx, css_file, launch};
use ui_widgets::control::{Slider, Switch};

const EN: &str = include_str!("../locales/en-US/design_controls.ftl");
const ZH: &str = include_str!("../locales/zh-CN/design_controls.ftl");

fn main() {
    if let Err(error) = start() {
        eprintln!("design_controls: {error}");
        std::process::exit(1);
    }
}

fn start() -> Result<(), ui_host::Error> {
    let language = ui_i18n::Language::layered(
        ui_i18n::LanguageChoice::Auto,
        &[],
        "en-US",
        &[("en-US", EN), ("zh-CN", ZH)],
    )
    .map_err(|error| ui_host::Error::Host(error.to_string()))?;
    let catalog = language.catalog();
    let title = catalog.text_by_id("controls-window").to_string();
    let sheets = StyleEnv::new()
        .sheet(css_file!("examples/design_controls/base.css"))
        .sheet(css_file!("examples/design_controls/md3_switch.css"))
        .sheet(css_file!("examples/design_controls/md3_slider.css"))
        .sheet(css_file!("examples/design_controls/fluent_switch.css"))
        .sheet(css_file!("examples/design_controls/fluent_slider.css"));
    let options = Options::new(title)
        .size(1000.0, 720.0)
        .min_size(760.0, 620.0)
        .fonts(["Noto Sans", "Noto Sans CJK SC"])
        .locales("en-US", &[("en-US", EN), ("zh-CN", ZH)])
        .stylesheet(sheets);
    launch(options, |window: &mut WindowCx<'_>| Page {
        md3_checked: window.signal(false),
        fluent_checked: window.signal(true),
        md3_value: window.signal(35.0),
        fluent_value: window.signal(65.0),
    })
}

#[derive(PartialEq, ui_host::Component)]
struct Page {
    md3_checked: Signal<bool>,
    fluent_checked: Signal<bool>,
    md3_value: Signal<f32>,
    fluent_value: Signal<f32>,
}

impl Component for Page {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        div()
            .column()
            .class("page")
            .child(text(cx.tr("controls-title")).class("title"))
            .child(text(cx.tr("controls-description")).class("description"))
            .child(
                div()
                    .row()
                    .class("columns")
                    .child(
                        div()
                            .column()
                            .class("card")
                            .child(text(cx.tr("controls-md3")).class("card-title"))
                            .child(text(cx.tr("controls-switch")).class("label"))
                            .child(
                                Switch::new(self.md3_checked.clone())
                                    .class("md3-switch")
                                    .disabled(false),
                            )
                            .child(text(cx.tr("controls-disabled")).class("caption"))
                            .child(
                                Switch::new(self.md3_checked.clone())
                                    .class("md3-switch")
                                    .disabled(true),
                            )
                            .child(text(cx.tr("controls-slider")).class("label"))
                            .child(
                                Slider::new(self.md3_value.clone())
                                    .class("md3-slider")
                                    .child(slider_label(self.md3_value.clone())),
                            )
                            .child(text(cx.tr("controls-disabled")).class("caption"))
                            .child(
                                Slider::new(self.md3_value.clone())
                                    .class("md3-slider")
                                    .child(slider_label(self.md3_value.clone()))
                                    .disabled(true),
                            )
                            .child(text(cx.tr("controls-md3-source")).class("source")),
                    )
                    .child(
                        div()
                            .column()
                            .class("card")
                            .child(text(cx.tr("controls-fluent")).class("card-title"))
                            .child(text(cx.tr("controls-switch")).class("label"))
                            .child(
                                Switch::new(self.fluent_checked.clone())
                                    .class("fluent-switch")
                                    .disabled(false),
                            )
                            .child(text(cx.tr("controls-disabled")).class("caption"))
                            .child(
                                Switch::new(self.fluent_checked.clone())
                                    .class("fluent-switch")
                                    .disabled(true),
                            )
                            .child(text(cx.tr("controls-slider")).class("label"))
                            .child(
                                Slider::new(self.fluent_value.clone())
                                    .class("fluent-slider")
                                    .child(slider_label(self.fluent_value.clone())),
                            )
                            .child(text(cx.tr("controls-disabled")).class("caption"))
                            .child(
                                Slider::new(self.fluent_value.clone())
                                    .class("fluent-slider")
                                    .child(slider_label(self.fluent_value.clone()))
                                    .disabled(true),
                            )
                            .child(text(cx.tr("controls-fluent-source")).class("source")),
                    ),
            )
            .child(text(cx.tr("controls-instructions")).class("instructions"))
    }
}

fn slider_label(value: Signal<f32>) -> View {
    View::reactive(move |cx| {
        let label = cx.tr_with(
            "controls-value",
            &[("value", ui_core::TranslationArg::Number(value.get() as f64))],
        );
        View::column().class("value-label").child(View::text(label))
    })
    .into()
}
