//! The application launch API: options, launch, views, components and reactive state.
//!
//! `ui-host` remains the one facade an application depends on. This module is the
//! application API it exposes; platform backends stay behind the target tables in
//! `Cargo.toml`.

pub use ui_core::foundation::geom::{Color, Corners, Insets, Point, Rect, Size};
pub use ui_core::foundation::id::Id;
pub use ui_core::layout::{Align, AxisSize, Grow, Overflow, OverlayAlign, SizeClass};
pub use ui_core::tree::slot::SlotName;
pub use ui_core::view::{
    Callback, Child, Children, Class, ComponentDefinition, ComponentInputs, ControlState,
    EventBindings, EventError, EventHandler, EventProps, FocusScope, Focusability, InitialFocus,
    LanguagePreference, MotionPreference, Popup, PopupAnchor, PopupDismissReason, Provided,
    Provider, Reactive, RestoreFocus, Role, StageClasses, StateSet, StyleFacts, TextStyleDecl,
    ThemePreference, TransitionClasses, View, WidgetState,
};
pub use ui_core::{
    Component, Cx, Div, Identity, InteractionAttributes, Interactive, Keyed, NodeAttributes,
    NodeElement, ParentElement, RootAttributes, Slotted, SpawnError, StyleAttributes, Styled,
    TaskHandle, TaskScope, Text, TextInput, TranslationArg, args,
    reactive::signal::{Memo, Signal, State},
    text::{Family, FontStyle, TextAlign, Weight},
};
pub use ui_css::{CompiledSheet, InlineStyle, StyleEnv, StyleSheet};
pub use ui_css_macro::{css, css_file};
pub use ui_platform::app::CloseReason;
pub use ui_platform::application::{
    AppCx, Application, CloseDecision, CloseRequest, Error, WindowCx, WindowHandle, WindowInfo,
    WindowOpen, WindowOpenError,
};
pub use ui_platform::{CssStyleResolver, CssViewExt, root_style_env};

pub mod prelude {
    pub use super::{
        AppCx, Application, Callback, CloseDecision, CloseReason, CloseRequest, Component,
        ComponentDefinition, ComponentInputs, CssViewExt, Cx, Div, EventBindings, EventError,
        EventHandler, EventProps, FocusScope, Focusability, Identity, InitialFocus, InlineStyle,
        InteractionAttributes, Interactive, Keyed, NodeAttributes, NodeElement, ParentElement,
        Popup, PopupAnchor, PopupDismissReason, Provided, Provider, Reactive, RestoreFocus,
        RootAttributes, Signal, Slotted, StyleAttributes, StyleEnv, Styled, Text, TextInput,
        TranslationArg, View, WindowCx, WindowOpen, args,
    };
    pub use crate::WebViewHostExt;
}

use std::rc::Rc;
use std::sync::Arc;

use ui_platform::app::{AppOptions, LanguagePolicy, MotionPolicy, ThemePolicy, WindowOptions};
use ui_platform::host::FontFace;

/// What an application asks for before any window exists.
pub struct Options {
    pub title: String,
    pub width: f32,
    pub height: f32,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    pub theme: ThemePreference,
    pub motion: MotionPreference,
    pub language: LanguagePreference,
    pub stylesheet: Option<StyleEnv>,
    /// The family stack text resolves through, best first.
    pub fonts: Vec<String>,
    /// Faces the application ships, registered before the first frame.
    pub faces: Vec<FontFace>,
    /// The application's own FTL sources, layered over the control package's.
    pub locales: Option<Locales>,
}

/// An application's translations: the tag its sources are complete in, and the sources.
pub struct Locales {
    pub fallback: String,
    pub sources: Vec<(String, String)>,
}

impl Options {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            width: 960.0,
            height: 640.0,
            min_width: None,
            min_height: None,
            theme: ThemePreference::System,
            motion: MotionPreference::System,
            language: LanguagePreference::System,
            stylesheet: None,
            fonts: Vec::new(),
            faces: Vec::new(),
            locales: None,
        }
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn min_size(mut self, width: f32, height: f32) -> Self {
        self.min_width = Some(width);
        self.min_height = Some(height);
        self
    }

    pub fn theme(mut self, theme: ThemePreference) -> Self {
        self.theme = theme;
        self
    }

    pub fn motion(mut self, motion: MotionPreference) -> Self {
        self.motion = motion;
        self
    }

    pub fn language(mut self, language: LanguagePreference) -> Self {
        self.language = language;
        self
    }

    pub fn stylesheet(mut self, sheet: impl Into<StyleEnv>) -> Self {
        self.stylesheet = Some(sheet.into());
        self
    }

    pub fn fonts(mut self, families: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.fonts = families.into_iter().map(Into::into).collect();
        self
    }

    /// Register a font face by the family name text will ask for.
    pub fn face(mut self, name: impl Into<String>, data: impl AsRef<[u8]>) -> Self {
        self.faces.push(FontFace {
            name: name.into(),
            data: Arc::from(data.as_ref()),
        });
        self
    }

    /// Ship the application's own Fluent sources; `fallback` is the tag they are
    /// complete in.
    pub fn locales(mut self, fallback: impl Into<String>, sources: &[(&str, &str)]) -> Self {
        self.locales = Some(Locales {
            fallback: fallback.into(),
            sources: sources
                .iter()
                .map(|(tag, source)| ((*tag).to_string(), (*source).to_string()))
                .collect(),
        });
        self
    }
}

/// Install a live stylesheet signal for a subtree.
pub fn styles(signal: Signal<StyleEnv>) -> Provider {
    let id = signal.id();
    let mut props = ui_core::Props::new();
    props.set(signal);
    Provider::new(ui_core::Env::with_props(None, (), props)).with_invalidates([id])
}

pub(crate) fn app_options(
    options: &Options,
    window: Option<WindowOptions>,
) -> Result<AppOptions, String> {
    let mut app_options = AppOptions {
        window,
        stack: options.fonts.clone(),
        fonts: options.faces.clone(),
        ..AppOptions::default()
    };
    app_options.theme = match options.theme {
        ThemePreference::System => ThemePolicy::FollowSystem,
        ThemePreference::Dark => ThemePolicy::Dark,
        ThemePreference::Light => ThemePolicy::Light,
    };
    app_options.motion = match options.motion {
        MotionPreference::System => MotionPolicy::FollowSystem,
        MotionPreference::Reduced => MotionPolicy::Reduced,
        MotionPreference::Full => MotionPolicy::Full,
    };
    app_options.languages = match &options.language {
        LanguagePreference::System => LanguagePolicy::System,
        LanguagePreference::Fixed(tags) => LanguagePolicy::Fixed(tags.clone()),
    };
    let language_choice = match &options.language {
        LanguagePreference::System => ui_i18n::LanguageChoice::Auto,
        LanguagePreference::Fixed(tags) => tags
            .first()
            .and_then(|tag| tag.parse().ok())
            .map(ui_i18n::LanguageChoice::Fixed)
            .unwrap_or(ui_i18n::LanguageChoice::Auto),
    };
    let style_root = root_style_env(None, options.stylesheet.as_ref());
    let language = match &options.locales {
        Some(locales) => {
            let sources: Vec<(&str, &str)> = locales
                .sources
                .iter()
                .map(|(tag, source)| (tag.as_str(), source.as_str()))
                .collect();
            ui_i18n::Language::layered(language_choice, &[], &locales.fallback, &sources)
        }
        None => ui_i18n::Language::builtin(language_choice, &[]),
    }
    .map_err(|error| format!("the application's catalogs did not load: {error}"))?;
    let language_source = ui_i18n::LanguageSource(Arc::clone(&language));
    let mut style_props = ui_core::Props::new();
    style_props.set(options.theme);
    style_props.set(options.motion);
    style_props.set(options.language.clone());
    style_props.set(Arc::new(language_source) as Arc<dyn ui_core::TranslationSource>);
    app_options.style_resolver = Some(Rc::new(CssStyleResolver::new()));
    app_options.style_env = Some(ui_core::Env::with_props(Some(style_root), (), style_props));
    Ok(app_options)
}

/// Run one independently initialized window until it closes.
pub fn launch<Root: Into<View> + 'static>(
    options: Options,
    build: impl FnOnce(&mut WindowCx<'_>) -> Root + 'static,
) -> Result<(), Error> {
    let title = options.title.clone();
    let mut window =
        WindowOptions::window("ui", title, (options.width as u32, options.height as u32));
    if let (Some(width), Some(height)) = (options.min_width, options.min_height) {
        window = window.with_min_size((width as u32, height as u32));
    }
    let app_options = app_options(&options, None).map_err(Error::Host)?;
    let opening = Rc::new(std::cell::RefCell::new(None));
    let submitted = Rc::clone(&opening);
    let result = run(app_options, move |cx| {
        *submitted.borrow_mut() = Some(cx.open_window(window, build));
        Ok(SingleWindow)
    });
    result?;
    match opening.borrow().as_ref().map(WindowOpen::try_result) {
        Some(Some(Ok(_))) => Ok(()),
        Some(Some(Err(error))) => Err(Error::Window(error)),
        _ => Err(Error::Window(WindowOpenError::RuntimeClosed)),
    }
}

struct SingleWindow;

impl Application for SingleWindow {}

/// Run a process-level coordinator on this target's backend.
pub fn run<Process: Application>(
    options: AppOptions,
    boot: impl FnOnce(&mut AppCx<'_>) -> Result<Process, Error> + 'static,
) -> Result<(), Error> {
    let backend = crate::connect().map_err(Error::Host)?;
    ui_platform::application::run(Box::new(backend), options, boot)
}
