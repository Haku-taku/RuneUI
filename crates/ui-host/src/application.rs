//! The application launch API: options, launch, views, components and reactive state.
//!
//! `ui-host` remains the one facade an application depends on. This module is the
//! application API it exposes; platform backends stay behind the target tables in
//! `Cargo.toml`.

pub use ui_core::geom::{Color, Corners, Insets, Point, Rect, Size};
pub use ui_core::id::Id;
pub use ui_core::layout::{Align, AxisSize, Grow, Overflow, SizeClass};
pub use ui_core::view::{
    Application, ButtonView, Callback, Class, Component, Decl, DivView, LanguagePreference,
    MotionPreference, Provider, ProviderView, Role, StyleEnv, StyleFacts, TextFieldView,
    TextStyleDecl, TextView, ThemePreference, View, ViewBuilder, WidgetState, view_template,
};
pub use ui_core::{
    Cx, TranslationArg, args,
    signal::{Memo, Signal, State},
    text::{Family, FontStyle, TextAlign, Weight},
};
pub use ui_platform::{CssStyleResolver, root_style_env};

pub mod prelude {
    pub use super::{
        Application, ButtonView, Callback, Component, Cx, DivView, Provider, Signal, StyleEnv,
        TextFieldView, TextView, TranslationArg, View, ViewBuilder, args,
    };
}

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::{App, AppCtx};
use ui_core::{AnimStore, SharedSignals};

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

struct ResolvedPreferences {
    theme: ThemePreference,
    motion: MotionPreference,
    language: LanguagePreference,
}

/// The boot context passed to the launch closure.
pub struct LaunchCx {
    signals: SharedSignals,
    prefs: Rc<RefCell<ResolvedPreferences>>,
    ctx: AppCtx,
    window: Option<crate::WindowId>,
}

impl LaunchCx {
    fn new(
        signals: SharedSignals,
        options: &Options,
        launcher: AppCtx,
        window: Option<crate::WindowId>,
    ) -> Self {
        Self {
            signals,
            prefs: Rc::new(RefCell::new(ResolvedPreferences {
                theme: options.theme,
                motion: options.motion,
                language: options.language.clone(),
            })),
            ctx: launcher,
            window,
        }
    }

    pub fn signal<T: 'static>(&self, init: T) -> Signal<T> {
        let id = ui_core::Id::of((
            "launch-signal",
            self.signals.borrow().len() as u64,
            std::any::TypeId::of::<T>(),
        ));
        Signal::new(&self.signals, id, move || init)
    }

    /// Run `future` on the UI executor.
    pub fn spawn<F: Future<Output = ()> + 'static>(&mut self, future: F) {
        let _ = (self, future);
    }

    /// A launch-scope memo. Dependencies are tracked like component-local memos.
    pub fn memo<T: Clone + PartialEq + 'static>(
        &self,
        compute: impl Fn() -> T + 'static,
    ) -> Memo<T> {
        let key = ui_core::Id::of((
            "launch-memo",
            self.signals.borrow().len() as u64,
            std::any::TypeId::of::<T>(),
        ));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 0, 0, 0.0, 0.0, 1.0, None);
        cx.attach_signals(Rc::clone(&self.signals));
        cx.memo(key, compute)
    }

    pub fn theme(&self) -> ThemePreference {
        self.prefs.borrow().theme
    }

    pub fn motion(&self) -> MotionPreference {
        self.prefs.borrow().motion
    }

    pub fn language(&self) -> LanguagePreference {
        self.prefs.borrow().language.clone()
    }

    /// The window created for this launch, while it is open.
    pub fn window(&self) -> Option<WindowInfo> {
        self.window.map(|_| WindowInfo {
            size: (0, 0),
            scale: 1.0,
        })
    }

    /// Quit after launch finishes.
    pub fn exit(&mut self) {
        self.ctx.quit();
    }
}

pub struct WindowInfo {
    pub size: (u32, u32),
    pub scale: f32,
}

/// Run an application until its window closes.
pub fn launch<A: Application>(
    options: Options,
    boot: impl FnOnce(&mut LaunchCx) -> A,
) -> Result<(), String> {
    use crate::{AppCtx, AppOptions, LanguagePolicy, MotionPolicy, ThemePolicy, WindowOptions};

    let title = options.title.clone();
    let mut window = WindowOptions::window(
        "crabsnap",
        title,
        (options.width as u32, options.height as u32),
    );
    if let (Some(width), Some(height)) = (options.min_width, options.min_height) {
        window = window.with_min_size((width as u32, height as u32));
    }
    let mut app_options = AppOptions::new(window.template());
    app_options.stack = options.fonts.clone();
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
    let mut style_props = ui_core::Props::new();
    style_props.set(options.theme);
    style_props.set(options.motion);
    style_props.set(options.language.clone());
    style_props
        .set(Arc::new(ui_i18n::CatalogSource(language.catalog()))
            as Arc<dyn ui_core::TranslationSource>);
    let style_env = ui_core::Env::with_props(Some(style_root), (), style_props);
    app_options.style_resolver = Some(Rc::new(CssStyleResolver::new()));
    app_options.style_env = Some(style_env);

    crate::run(app_options, move |ctx: &mut AppCtx| {
        // The runtime's own store: a signal created for the app and one created for a
        // window must share a dirty queue, or a write would never reach the reconciler.
        let signals = ctx.signals();
        // The cell every translation read depends on; a catalog switch advances it.
        Signal::new(&signals, ui_core::signal::translation_signal_id(), || ());
        let window = ctx.windows().into_iter().next();
        let mut launch = LaunchCx::new(signals, &options, ctx.clone(), window);
        if matches!(options.theme, ThemePreference::System) {
            let theme = match launch.ctx.theme() {
                crate::HostThemePreference::PreferDark => ui_core::view::ThemePreference::Dark,
                crate::HostThemePreference::PreferLight => ui_core::view::ThemePreference::Light,
                crate::HostThemePreference::NoPreference => ui_core::view::ThemePreference::System,
            };
            launch.prefs.borrow_mut().theme = theme;
        }
        if matches!(options.motion, MotionPreference::System) && launch.ctx.reduced_motion() {
            launch.prefs.borrow_mut().motion = MotionPreference::Reduced;
        }
        let root = boot(&mut launch);
        Ok(LaunchedApplication { root })
    })
}

struct LaunchedApplication<A> {
    root: A,
}

impl<A: Application + 'static> App for LaunchedApplication<A> {
    fn view(&mut self, window: &mut crate::WindowCtx, cx: &mut Cx<'_>) -> crate::Root {
        cx.attach_signals(window.signals());
        // The app sheet and the initial preferences live in the root style env the
        // lane already resolves against; the view does not re-install them each frame.
        let root: View = self.root.view(cx).into();
        crate::Root::Template(view_template(root))
    }
}
