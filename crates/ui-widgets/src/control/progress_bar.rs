//! Determinate progress without a second task model or animation clock.

use ui_core::input::event::{SemanticRange, Semantics};
use ui_core::view::Role;
use ui_core::{
    Component, Cx, Identity, Interactive, NodeElement, ParentElement, RootAttributes, View,
};
use ui_css::{CustomPropertyDeclaration, CustomPropertyValue, Declaration, InlineStyle, TokenList};
use ui_platform::CssViewExt;

/// A named, non-interactive progress indicator over a normalized fraction.
///
/// The owner supplies worker progress. Unknown totals should use a separate
/// status description rather than fabricate zero percent.
#[derive(PartialEq, ui_core::Component)]
pub struct ProgressBar {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    name: String,
    fraction: f64,
}

impl ProgressBar {
    /// Supply a caller-localized name and a fraction in `0..=1`.
    pub fn new(name: impl Into<String>, fraction: f64) -> Self {
        let fraction = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            log::warn!("ProgressBar received non-finite progress; using zero");
            0.0
        };
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            name: name.into(),
            fraction,
        }
    }
}

impl Component for ProgressBar {
    fn view(&self, _cx: &mut Cx<'_>) -> impl Into<View> {
        let mut root = ui_core::div()
            .class("ui-progress-bar")
            .role(Role::PROGRESS)
            .accessible_name(self.name.clone())
            .semantics(Semantics {
                range: Some(SemanticRange {
                    minimum: 0.0,
                    maximum: 1.0,
                    value: Some(self.fraction),
                }),
                ..Default::default()
            });
        match TokenList::parse(&format!("{}%", self.fraction * 100.0)) {
            Ok(tokens) => {
                root = root.css(InlineStyle::new(vec![Declaration::Custom(
                    CustomPropertyDeclaration::new(
                        "--ui-progress".into(),
                        CustomPropertyValue::Tokens(tokens),
                    ),
                )]));
            }
            Err(error) => log::error!("ProgressBar percentage could not be encoded: {error:?}"),
        }
        root.child(ui_core::div().class("ui-progress-fill"))
    }
}
