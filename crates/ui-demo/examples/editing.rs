use ui_core::input::edit::{EditDecision, TextEditor};
use ui_core::input::ime::ContentPurpose;
use ui_core::{EventKind, Key, KeyChord, Modifiers, Sense, ShortcutId};
use ui_host::{
    Component, Cx, Div, Interactive, Keyed, LanguagePreference, NodeElement, Options,
    ParentElement, Role, Signal, StyleEnv, Styled, Text, TextInput, View, WindowCx, css_file,
    launch,
};
use ui_widgets::control::{Field, TextArea};

const EN: &str = include_str!("../locales/en-US/editing.ftl");
const ZH: &str = include_str!("../locales/zh-CN/editing.ftl");
const SAMPLE: &str = "a汉e\u{301}👩‍💻 left right 0123456789";
const PURPOSES: [ContentPurpose; 5] = [
    ContentPurpose::Normal,
    ContentPurpose::Email,
    ContentPurpose::Number,
    ContentPurpose::Search,
    ContentPurpose::Time,
];

struct AcceptanceLogger;

impl log::Log for AcceptanceLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("[{} {}] {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

fn main() {
    static LOGGER: AcceptanceLogger = AcceptanceLogger;
    match log::set_logger(&LOGGER) {
        Ok(()) => log::set_max_level(log::LevelFilter::Debug),
        Err(error) => eprintln!("editing: logger unavailable: {error}"),
    }
    let language = std::env::var("EDITING_LOCALE").unwrap_or_else(|_| "zh-CN".into());
    let options = Options::new("C6 TextInput acceptance")
        .size(1100.0, 860.0)
        .min_size(760.0, 600.0)
        .fonts([
            "Inter",
            "Segoe UI",
            "Noto Sans CJK SC",
            "Microsoft YaHei UI",
        ])
        .language(LanguagePreference::Fixed(vec![language]))
        .locales("en-US", &[("en-US", EN), ("zh-CN", ZH)])
        .stylesheet(
            StyleEnv::new()
                .sheet(ui_widgets::control::style::sheet())
                .sheet(css_file!("examples/editing.css")),
        );
    if let Err(error) = launch(options, |window: &mut WindowCx<'_>| EditingAcceptance {
        revealed: window.signal(false),
        purpose: window.signal(0),
        password: window.signal(TextEditor::new(SAMPLE)),
        multiline: window.signal(TextEditor::new(format!(
            "{SAMPLE}\n{SAMPLE}\n{SAMPLE}\n{SAMPLE}\n{SAMPLE}\n{SAMPLE}"
        ))),
    }) {
        eprintln!("editing: {error}");
        std::process::exit(1);
    }
}

#[derive(Clone, Component, PartialEq)]
struct EditingAcceptance {
    revealed: Signal<bool>,
    purpose: Signal<usize>,
    password: Signal<TextEditor>,
    multiline: Signal<TextEditor>,
}

fn action(label: String, name: &'static str, callback: impl Fn() + 'static) -> Div {
    Div::new()
        .class("action")
        .role(Role::BUTTON)
        .sense(Sense::FOCUSABLE)
        .shortcut(KeyChord::new(Key::Enter, Modifiers::NONE), ShortcutId(name))
        .shortcut(KeyChord::new(Key::Space, Modifiers::NONE), ShortcutId(name))
        .on(EventKind::Click | EventKind::Shortcut, move |event| {
            event.stop();
            callback();
        })
        .child(Text::new(label))
}

fn field(cx: &Cx<'_>, label: &str, input: TextInput) -> Div {
    Div::new()
        .column()
        .class("field")
        .child(Text::new(cx.tr(label)).class("label"))
        .child(input.class("input"))
}

impl Component for EditingAcceptance {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let revealed = self.revealed.get();
        let purpose = PURPOSES[self.purpose.get() % PURPOSES.len()];
        let toggle = self.revealed.clone();
        let cycle = self.purpose.clone();
        let reset = self.password.clone();
        let toggle_key = self.revealed.clone();
        let cycle_key = self.purpose.clone();
        let reset_key = self.password.clone();
        let multiline = self.multiline.clone();
        Div::new()
            .column()
            .fill()
            .class("page")
            .window_shortcut(KeyChord::new(Key::Function(2), Modifiers::NONE), ShortcutId("reveal"))
            .window_shortcut(KeyChord::new(Key::Function(3), Modifiers::NONE), ShortcutId("purpose"))
            .window_shortcut(KeyChord::new(Key::Function(4), Modifiers::NONE), ShortcutId("reset"))
            .on(EventKind::Shortcut, move |event| match event.shortcut {
                Some(ShortcutId("reveal")) => toggle_key.update(|value| *value = !*value),
                Some(ShortcutId("purpose")) => cycle_key.update(|value| *value = (*value + 1) % PURPOSES.len()),
                Some(ShortcutId("reset")) => reset_key.update(|editor| { editor.set_text(SAMPLE); }),
                _ => {}
            })
            .child(Text::new(cx.tr("editing-title")).class("title"))
            .child(Text::new(cx.tr("editing-intro")).class("muted"))
            .child(Div::new().row().class("actions")
                .child(action(cx.tr(if revealed { "editing-hide" } else { "editing-reveal" }), "reveal", move || toggle.update(|value| *value = !*value)))
                .child(action(cx.tr("editing-purpose"), "purpose", move || cycle.update(|value| *value = (*value + 1) % PURPOSES.len())))
                .child(action(cx.tr("editing-reset"), "reset", move || reset.update(|editor| { editor.set_text(SAMPLE); }))))
            .child(Div::new().row().class("columns")
                .child(field(cx, "editing-normal", TextInput::new().key("normal").placeholder(cx.tr("editing-placeholder"))))
                .child(field(cx, "editing-password", TextInput::new().key("password").editor(self.password.clone()).password(true).obscured(!revealed))))
            .child(Div::new().row().class("columns")
                .child(field(cx, "editing-pin", TextInput::new().key("pin").input_purpose(ContentPurpose::Pin).text_value("123456").obscured(!revealed)))
                .child(field(cx, "editing-han", TextInput::new().key("han").placeholder(cx.tr("editing-han-placeholder")).input_filter(|proposal| {
                    if proposal.after.text.chars().all(|character| matches!(character as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0x20000..=0x323af)) {
                        EditDecision::Accept
                    } else {
                        EditDecision::Reject
                    }
                }))))
            .child(Div::new().row().class("columns")
                .child(Field::new(cx.tr("editing-multiline"), move |control| {
                    control.apply(TextArea::new(multiline.clone())
                        .key("multiline")
                        .class("input")
                        .class("multiline")
                        .input_purpose(ContentPurpose::Password)
                        .obscured(!revealed))
                }).key("multiline-field").class("field"))
                .child(Div::new().column().class("field")
                    .child(Text::new(cx.tr("editing-native-purpose")).class("label"))
                    .child(Text::new(format!("{purpose:?}")).class("muted"))
                    .child(TextInput::new().key("purpose").class("input").input_purpose(purpose).placeholder(cx.tr("editing-placeholder")))))
            .child(Text::new(cx.tr("editing-checklist")).class("checklist"))
            .child(Text::new(cx.tr("editing-warning")).class("muted"))
    }
}
