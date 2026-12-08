//! Labels and messages around one explicitly associated control.

use std::cell::Cell;
use std::rc::Rc;

use ui_core::input::handlers::EventKind;
use ui_core::{
    Component, Cx, ElementRef, Focusability, Id, Identity, Interactive, NodeElement, ParentElement,
    RootAttributes, View,
};

#[derive(Clone)]
struct ControlBuilder(Rc<dyn Fn(FieldControl) -> View>);

impl PartialEq for ControlBuilder {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Relations for one primary control, consumed once by the field's builder.
pub struct FieldControl {
    target: ElementRef,
    label: ElementRef,
    descriptions: Vec<ElementRef>,
    required: bool,
    invalid: bool,
    applied: Rc<Cell<bool>>,
}

impl FieldControl {
    /// Append external descriptions after this field's error and hint.
    pub fn described_by(mut self, descriptions: impl IntoIterator<Item = ElementRef>) -> Self {
        self.descriptions.extend(descriptions);
        self
    }

    /// Associate the actual input, preserving its concrete type and editing behavior.
    ///
    /// Configure an existing binding through `Field::control_ref`, not another `bind`.
    pub fn apply<N: NodeElement + Interactive>(self, control: N) -> N {
        self.applied.set(true);
        control
            .bind(&self.target)
            .labelled_by([self.label])
            .described_by(self.descriptions)
            .required(self.required)
            .invalid(self.invalid)
    }
}

/// A label and optional messages around one caller-built control.
///
/// The builder must consume its `FieldControl` with `apply`. Root attributes and
/// `bind` address the outer field; `control_ref` addresses the actual input.
#[derive(PartialEq, ui_core::Component)]
pub struct Field {
    #[ui(root)]
    root: RootAttributes,
    #[ui(key)]
    identity: Identity,
    label: String,
    description: String,
    error: String,
    required: bool,
    invalid: bool,
    control: Option<ElementRef>,
    build: ControlBuilder,
}

impl Field {
    /// Compose one primary control with a caller-localized, nonempty visible label.
    pub fn new<Output: Into<View>>(
        label: impl Into<String>,
        build: impl Fn(FieldControl) -> Output + 'static,
    ) -> Self {
        Self {
            root: RootAttributes::default(),
            identity: Identity::default(),
            label: label.into(),
            description: String::new(),
            error: String::new(),
            required: false,
            invalid: false,
            control: None,
            build: ControlBuilder(Rc::new(move |control| build(control).into())),
        }
    }

    /// Reuse an existing binding for the primary control.
    pub fn control_ref(mut self, control: &ElementRef) -> Self {
        self.control = Some(control.clone());
        self
    }

    /// Keep localized guidance visible alongside any validation error.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Supply localized error text; it is shown only while `invalid` is true.
    pub fn error(mut self, error: impl Into<String>) -> Self {
        self.error = error.into();
        self
    }

    /// Declare a requirement without validating or changing the editing model.
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Project the owner's validation result to the control and error part.
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }
}

impl Component for Field {
    fn view(&self, cx: &mut Cx<'_>) -> impl Into<View> {
        let internal = cx
            .use_signal(Id::str("ui-field/control"), ElementRef::new)
            .get();
        let target = self.control.clone().unwrap_or(internal);
        let label = cx
            .use_signal(Id::str("ui-field/label"), ElementRef::new)
            .get();
        let description = cx
            .use_signal(Id::str("ui-field/description"), ElementRef::new)
            .get();
        let error = cx
            .use_signal(Id::str("ui-field/error"), ElementRef::new)
            .get();
        let mut descriptions = Vec::new();
        if self.invalid && !self.error.is_empty() {
            descriptions.push(error.clone());
        }
        if !self.description.is_empty() {
            descriptions.push(description.clone());
        }
        let applied = Rc::new(Cell::new(false));
        let input = (self.build.0)(FieldControl {
            target: target.clone(),
            label: label.clone(),
            descriptions,
            required: self.required,
            invalid: self.invalid,
            applied: Rc::clone(&applied),
        });
        if !applied.get() {
            log::warn!("Field builder did not associate its primary control");
        }
        if self.label.trim().is_empty() {
            log::warn!("Field requires a nonempty localized label");
        }
        let mut root = ui_core::div()
            .column()
            .class("ui-field")
            .child(
                ui_core::text(self.label.clone())
                    .bind(&label)
                    .accessible_name(self.label.clone())
                    .class("ui-field-label")
                    .focusability(Focusability::None)
                    .on(EventKind::Click, move |event| {
                        event.focus(&target);
                        event.stop();
                    }),
            )
            .child(input);
        if self.required {
            root = root.class("required");
        }
        if self.invalid {
            root = root.class("invalid");
        }
        if self.invalid && !self.error.is_empty() {
            root = root.child(
                ui_core::text(self.error.clone())
                    .bind(&error)
                    .accessible_name(self.error.clone())
                    .class("ui-field-error"),
            );
        }
        if !self.description.is_empty() {
            root = root.child(
                ui_core::text(self.description.clone())
                    .bind(&description)
                    .accessible_name(self.description.clone())
                    .class("ui-field-description"),
            );
        }
        root
    }
}
