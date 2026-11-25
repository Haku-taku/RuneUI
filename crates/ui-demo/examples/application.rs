//! The application API on a real window: options, launch, a component tree, a signal, a
//! reactive leaf, a theme provider and the application's own translations.
//!
//! The counter's count is a reactive leaf, so pressing the button rebuilds only that
//! leaf; the buttons and the page are not re-declared. The theme button writes the
//! signal a `Provider::Theme` node carries, so the style pass re-resolves and repaints
//! without running a scope.

use ui_host::{
    Application, Component, Cx, LaunchCx, Options, Provider, Signal, ThemePreference, View,
    ViewBuilder, launch,
};

const EN: &str = include_str!("../locales/en-US/application.ftl");
const ZH: &str = include_str!("../locales/zh-CN/application.ftl");

const SHEET: &str = r#"
@button {
    background-color: #2563eb;
    padding: 10px 18px;
    border-radius: 10px;
    cursor: pointer;
    transition: backgroud-color 1s;
}
@button:hover {
    background-color: #1d4ed8;
}
@button:pressed {
    background-color: #66ccff;
}
.page {
    background-color: #ffffff;
}
.title {
    color: #111827;
}
.count {
    color: #374151;
}
@media (prefers-color-scheme: dark) {
    .page {
        background-color: #111827;
    }
    .title {
        color: #f9fafb;
    }
    .count {
        color: #d1d5db;
    }
    @button {
        background-color: #3b82f6;
    }
}
"#;

fn main() {
    let options = Options::new("The application API")
        .size(640.0, 420.0)
        .min_size(480.0, 360.0)
        .fonts(["Segoe UI", "Noto Sans CJK SC"])
        .locales("en-US", &[("en-US", EN), ("zh-CN", ZH)])
        .stylesheet(SHEET);
    if let Err(error) = launch(options, |cx| CounterApp::new(cx)) {
        eprintln!("application: {error}");
        std::process::exit(1);
    }
}

struct CounterApp {
    count: Signal<i64>,
    theme: Signal<ThemePreference>,
}

impl CounterApp {
    fn new(cx: &mut LaunchCx) -> Self {
        Self {
            count: cx.signal(0_i64),
            theme: cx.signal(cx.theme()),
        }
    }
}

impl Application for CounterApp {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        // The provider is the root's child: the page resolves colors against the theme
        // signal, and a write repaints without running this view again.
        View::provide(Provider::Theme(self.theme.clone())).child(Counter {
            count: self.count.clone(),
            theme: self.theme.clone(),
        })
    }
}

#[derive(Clone, PartialEq)]
struct Counter {
    count: Signal<i64>,
    theme: Signal<ThemePreference>,
}

impl Component for Counter {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let count = self.count.clone();
        View::column()
            .fill()
            .align(ui_host::Align::Center)
            .gap(16.0)
            .padding(32.0)
            .class("page")
            .child(
                View::text(cx.tr("application-title"))
                    .font_size(28.0)
                    .class("title"),
            )
            .child(View::reactive(move |cx| {
                // `args!` names each argument by its variable, so this shadows the handle
                // with the value the catalog formats as `$count`.
                let count = count.get();
                View::text(cx.tr_with("application-count", ui_host::args![count])).class("count")
            }))
            .child(
                View::row()
                    .gap(12.0)
                    .child(View::button(cx.tr("application-bump")).primary().on_click({
                        let count = self.count.clone();
                        move || {
                            count.update(|value| *value += 1);
                        }
                    }))
                    .child(
                        View::button(cx.tr("application-theme"))
                            .primary()
                            .on_click({
                                let theme = self.theme.clone();
                                move || {
                                    theme.update(|preference| {
                                        *preference = match preference {
                                            ThemePreference::Dark => ThemePreference::Light,
                                            _ => ThemePreference::Dark,
                                        };
                                    });
                                }
                            }),
                    ),
            )
    }
}
