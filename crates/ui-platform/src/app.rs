//! The application contract: one process-level app, one window type, one set of options.
//!
//! An app is created once and draws every window; the runner owns the loop, the backend and
//! the per-window engines. Options are given at creation. What can legitimately change while
//! the process runs — the colour-scheme policy, the languages, the font stack, a window's
//! smallest size or title — has a method here, and the runner applies it to every window.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ui_core::input::change::Change;
use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::render::draw::ImageEntry;
use ui_core::{Event, Id, Modifiers, SharedSignals};

use crate::chooser::{ChooserAnswer, ChooserRequest};
use crate::element::Element;
use crate::file_icons::FileIcons;
use crate::file_operation::FileOperations;
use crate::host::{FontFace, HostExtensions, SurfaceId};
use crate::jobs::Jobs;
use crate::listing::Listings;
use crate::menu::{MenuStyle, TextMenuLabels};
use crate::output::OutputInfo;
use crate::places::{Device, Place};
use crate::search::Searches;
use crate::shell_menu::ShellMenuHost;
use crate::theme::{ThemeHandle, ThemePreference};
use crate::thumbnails::Thumbnails;
use crate::tray::{Icon, Menu, Tray, TrayEvent, TrayId};
use crate::volumes::Volumes;
use crate::watch::Watches;
use crate::window::{LayerSpec, SurfaceSpec};

/// A window this process opened.
///
/// Stable for the window's whole life and never reused, so a value held after its window
/// closed cannot name a later one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(u64);

impl WindowId {
    pub(crate) const fn from_surface(id: SurfaceId) -> Self {
        Self(id.value())
    }

    pub(crate) const fn value(self) -> u64 {
        self.0
    }
}

/// Which frame pipeline drives a window, as the window is opened.
///
/// The lane has to be known before the first `view`: the element lane and the template lane
/// configure the build context differently. Transitional: the element lane and this choice
/// are removed in migration step 6, when every window is a template.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lane {
    #[default]
    Element,
    Template,
}

/// What a window is and, for a dialog, which window it belongs to.
#[derive(Clone, Debug)]
pub struct WindowOptions {
    pub spec: SurfaceSpec,
    /// The window this one belongs to: a dialog closes with it and is stacked above it.
    pub parent: Option<WindowId>,
    /// Which lane draws this window; `view` must return the matching `Root` variant.
    pub lane: Lane,
}

impl WindowOptions {
    /// A window the window manager places, decorates and stacks.
    pub fn window(app_id: impl Into<String>, title: impl Into<String>, size: (u32, u32)) -> Self {
        Self {
            spec: SurfaceSpec::window(app_id, title, size),
            parent: None,
            lane: Lane::Element,
        }
    }

    /// A dialog of `parent`; the platform stacks it above and closes it with the parent.
    pub fn dialog(
        app_id: impl Into<String>,
        title: impl Into<String>,
        size: (u32, u32),
        parent: WindowId,
    ) -> Self {
        Self {
            spec: SurfaceSpec::dialog(app_id, title, size),
            parent: Some(parent),
            lane: Lane::Element,
        }
    }

    /// A layer surface the engine places; see [`LayerSpec`].
    pub fn layer(
        app_id: impl Into<String>,
        namespace: impl Into<String>,
        layer: LayerSpec,
    ) -> Self {
        Self {
            spec: SurfaceSpec::layer(app_id, namespace, layer),
            parent: None,
            lane: Lane::Element,
        }
    }

    /// Draw this window on the retained lane; its `view` returns `Root::View`.
    pub fn template(mut self) -> Self {
        self.lane = Lane::Template;
        self
    }

    pub fn with_min_size(mut self, size: (u32, u32)) -> Self {
        self.spec = self.spec.with_min_size(size);
        self
    }

    pub fn with_modal(mut self, modal: bool) -> Self {
        self.spec = self.spec.with_modal(modal);
        self
    }
}

/// How the process's colour scheme follows the desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePolicy {
    /// Follow the desktop's preference, falling back to the app's own choice.
    #[default]
    FollowSystem,
    /// Use the light scheme whatever the desktop says.
    Light,
    /// Use the dark scheme whatever the desktop says.
    Dark,
}

impl ThemePolicy {
    fn resolve(self, system: ThemePreference) -> ThemePreference {
        match self {
            Self::FollowSystem => system,
            Self::Light => ThemePreference::PreferLight,
            Self::Dark => ThemePreference::PreferDark,
        }
    }
}

/// How animation follows the desktop's reduced-motion preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionPolicy {
    #[default]
    FollowSystem,
    /// Full motion whatever the desktop asks for.
    Full,
    /// No motion, for an app that must not animate.
    Reduced,
}

impl MotionPolicy {
    fn resolve(self, system: Option<bool>) -> bool {
        match self {
            Self::FollowSystem => system.unwrap_or(false),
            Self::Full => false,
            Self::Reduced => true,
        }
    }
}

/// Which languages the process's text resolves through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguagePolicy {
    /// The desktop's preference, read from the platform.
    System,
    /// A fixed list, most preferred first, as BCP-47 tags.
    Fixed(Vec<String>),
}

impl Default for LanguagePolicy {
    fn default() -> Self {
        Self::System
    }
}

impl LanguagePolicy {
    fn resolve(&self, system: &[String]) -> Vec<String> {
        match self {
            Self::System => system.to_vec(),
            Self::Fixed(tags) => tags.clone(),
        }
    }
}

/// How a process presents and paces its frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RendererOptions {
    /// Draw on every turn instead of one frame per composition callback.
    pub uncapped: bool,
    /// Present through the CPU rasterizer even when a GPU is available.
    pub cpu_presenter: bool,
    /// Render at this many device pixels per logical pixel, where a GPU presenter exists.
    pub supersample: u32,
}

impl Default for RendererOptions {
    fn default() -> Self {
        Self {
            uncapped: false,
            cpu_presenter: false,
            supersample: 1,
        }
    }
}

/// When the process ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuitPolicy {
    /// The loop ends when the last window closes.
    #[default]
    LastWindowClosed,
    /// The loop ends only when the app asks; a window closing is only that window's end.
    Explicit,
}

/// Scripted input and a bounded run, for a probe or a showcase.
///
/// Production passes `None`; a script never replaces the platform's own input, it is fed to
/// the oldest window one event per frame, after that window's first frame.
#[derive(Clone, Debug, Default)]
pub struct Script {
    pub events: Vec<Event>,
    /// Stop after this long.
    pub duration: Option<Duration>,
    /// Stop this long after the first frame.
    pub close_after: Option<Duration>,
    /// The pointer the scripted events leave behind, until the script runs out.
    pub pointer: Option<ui_core::foundation::geom::Point>,
    /// Write the first drawn frame here.
    pub dump: Option<PathBuf>,
    /// Print a frame rate once a second.
    pub heartbeat: bool,
}

/// What the platform behind this window can answer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Capabilities {
    pub popup: bool,
    pub panel_window: bool,
    pub dialog: bool,
    pub layer: bool,
    pub tray: bool,
    pub hotkeys: bool,
    pub shell_menu: bool,
    pub chooser: bool,
    pub thumbnails: bool,
    pub file_icons: bool,
    pub listings: bool,
    pub file_operations: bool,
    pub searches: bool,
    pub watches: bool,
    pub volumes: bool,
    /// The desktop's reduced-motion answer, when it states one.
    pub reduced_motion: Option<bool>,
    /// The output's refresh rate, when the platform reports one.
    pub refresh_hz: Option<f32>,
}

/// Everything a process is created with.
pub struct AppOptions {
    /// The first window; `None` starts a process with no window at all (a daemon).
    pub window: Option<WindowOptions>,
    pub fonts: Vec<FontFace>,
    pub stack: Vec<String>,
    pub images: Vec<ImageEntry>,
    pub shortcuts: Vec<(KeyChord, ShortcutId)>,
    /// Chords the desktop delivers while the process holds no focus. A bind the platform
    /// refuses fails the run: the app declared them as part of what it is.
    pub hotkeys: Vec<(KeyChord, ShortcutId)>,
    /// The process's local channel every run listens on; `App::message` answers it.
    pub channel: Option<String>,
    pub theme: ThemePolicy,
    pub motion: MotionPolicy,
    pub languages: LanguagePolicy,
    pub renderer: RendererOptions,
    pub quit: QuitPolicy,
    pub script: Option<Script>,
    /// The application API's style pass, installed on template windows.
    pub style_resolver: Option<Rc<crate::style_pass::CssStyleResolver>>,
    /// The application API's root style environment.
    pub style_env: Option<Arc<ui_core::Env>>,
}

impl AppOptions {
    /// A process whose first window is `window`.
    pub fn new(window: WindowOptions) -> Self {
        Self {
            window: Some(window),
            ..Self::default()
        }
    }

    /// A process with no window: a tray icon, a hotkey daemon, a command.
    pub fn daemon() -> Self {
        Self::default()
    }

    pub fn with_font(mut self, face: FontFace) -> Self {
        self.fonts.push(face);
        self
    }

    pub fn with_stack(mut self, families: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.stack = families.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_image(mut self, image: ImageEntry) -> Self {
        self.images.push(image);
        self
    }

    pub fn with_shortcut(mut self, chord: KeyChord, id: ShortcutId) -> Self {
        self.shortcuts.push((chord, id));
        self
    }

    /// Bind a chord the desktop delivers even when the process has no focus.
    pub fn with_hotkey(mut self, chord: KeyChord, id: ShortcutId) -> Self {
        self.hotkeys.push((chord, id));
        self
    }

    /// Serve the process's local channel under `name`.
    pub fn with_channel(mut self, name: impl Into<String>) -> Self {
        self.channel = Some(name.into());
        self
    }

    pub fn with_theme(mut self, theme: ThemePolicy) -> Self {
        self.theme = theme;
        self
    }

    pub fn with_motion(mut self, motion: MotionPolicy) -> Self {
        self.motion = motion;
        self
    }

    pub fn with_languages(mut self, languages: LanguagePolicy) -> Self {
        self.languages = languages;
        self
    }

    pub fn with_renderer(mut self, renderer: RendererOptions) -> Self {
        self.renderer = renderer;
        self
    }

    pub fn with_quit(mut self, quit: QuitPolicy) -> Self {
        self.quit = quit;
        self
    }

    pub fn with_script(mut self, script: Script) -> Self {
        self.script = Some(script);
        self
    }
}

impl Default for AppOptions {
    fn default() -> Self {
        Self {
            window: None,
            fonts: Vec::new(),
            stack: Vec::new(),
            images: Vec::new(),
            shortcuts: Vec::new(),
            hotkeys: Vec::new(),
            channel: None,
            theme: ThemePolicy::default(),
            motion: MotionPolicy::default(),
            languages: LanguagePolicy::default(),
            renderer: RendererOptions::default(),
            quit: QuitPolicy::default(),
            script: None,
            style_resolver: None,
            style_env: None,
        }
    }
}

/// One frame's root: the old element pipeline or the template pipeline.
///
/// The engine owns both; an app names neither's internals.
pub enum Root {
    Element(Box<dyn Element>),
    View(ui_core::view::View),
}

impl Root {
    pub fn element(element: impl Element + 'static) -> Self {
        Self::Element(Box::new(element))
    }

    pub fn view(view: impl Into<ui_core::view::View>) -> Self {
        Self::View(view.into())
    }
}

impl From<Box<dyn Element>> for Root {
    fn from(element: Box<dyn Element>) -> Self {
        Self::Element(element)
    }
}

impl From<ui_core::view::View> for Root {
    fn from(view: ui_core::view::View) -> Self {
        Self::View(view)
    }
}

/// User code: one instance per process, drawing every window and answering the loop.
pub trait App {
    /// This window's root for this frame. `window.id()` names which window is being drawn.
    fn view(&mut self, window: &mut WindowCtx, cx: &mut ui_core::cx::Cx<'_>) -> Root;

    /// A control in `window` reported a semantic change. `ctx` carries the same mutations
    /// `view` has, so an answer may open a window, change the theme or quit.
    fn changed(&mut self, _window: WindowId, _id: Id, _change: Change, _ctx: &mut AppCtx) -> bool {
        false
    }

    /// A process-level shortcut fired while `window` had the keyboard.
    fn shortcut(
        &mut self,
        _window: WindowId,
        _id: ShortcutId,
        _held: Modifiers,
        _ctx: &mut AppCtx,
    ) -> bool {
        false
    }

    /// The look of the engine's own menu, resolved by the app for `window`.
    fn menu_style(&self, _window: WindowId) -> Option<MenuStyle> {
        None
    }

    /// The loop's own turn: state that changes without an event (a timer, a job's answer).
    fn on_turn(&mut self, _ctx: &mut AppCtx) {}

    /// `id` left the screen. A window closed by the app names `Programmatic`; one the user
    /// or the window manager closed names `Platform`.
    fn window_closed(&mut self, _id: WindowId, _reason: CloseReason, _ctx: &mut AppCtx) {}

    /// A registered hotkey fired; true means the press was consumed.
    fn hotkey(&mut self, _id: ShortcutId, _ctx: &mut AppCtx) -> bool {
        false
    }

    fn tray(&mut self, _id: TrayId, _event: TrayEvent, _ctx: &mut AppCtx) {}

    /// A message arrived on the process's local channel.
    fn message(&mut self, _bytes: &[u8], _reply: &mut dyn crate::ipc::Reply, _ctx: &mut AppCtx) {}

    /// The loop is about to end; the app releases what it owns.
    fn quit(&mut self, _ctx: &mut AppCtx) {}
}

/// Why a window left the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The user or the window manager closed it.
    Platform,
    /// The app asked it to close.
    Programmatic,
    /// Its parent closed.
    Parent,
}

/// The services this process's platform provides, fixed for its life.
#[derive(Clone)]
pub(crate) struct Services {
    pub extensions: HostExtensions,
    pub tasks: ui_core::TaskScope,
    pub jobs: Jobs,
    pub thumbnails: Option<Thumbnails>,
    pub file_icons: Option<FileIcons>,
    pub listings: Option<Listings>,
    pub file_operations: Option<FileOperations>,
    pub shell_menu: Option<Arc<dyn ShellMenuHost>>,
    pub searches: Option<Searches>,
    pub watches: Option<Watches>,
    pub volumes: Option<Volumes>,
    pub places: Vec<Place>,
    pub devices: Vec<Device>,
}

/// State the app may change from anywhere, and the runner applies between frames.
pub(crate) struct Control {
    pub extensions: HostExtensions,
    pub window_info:
        ui_core::foundation::collections::FastMap<WindowId, crate::application::WindowInfo>,
    pub tasks: ui_core::TaskScope,
    pub window_tasks:
        ui_core::foundation::collections::FastMap<WindowId, ui_core::tasks::TaskOwner>,
    /// The id the next window gets; the host allocates from the same counter.
    pub next_window: Rc<Cell<u64>>,
    /// Windows the runner has opened and not yet reported closed.
    pub open: ui_core::foundation::collections::FastSet<WindowId>,
    pub pending: Vec<PendingWindow>,
    pub close: Vec<(WindowId, CloseReason)>,
    pub frames: Vec<WindowId>,
    pub pending_builds: Vec<WindowId>,
    pub quit: bool,
    pub theme: ThemePolicy,
    pub motion: MotionPolicy,
    pub languages: LanguagePolicy,
    /// The fallback stack every window currently resolves through.
    pub stack: Vec<String>,
    /// A stack change the runner has not applied yet.
    pub font_stack: Option<Vec<String>>,
    /// Every face the process has, including the ones the options named.
    pub fonts: Vec<FontFace>,
    pub images: Vec<ImageEntry>,
    pub shortcuts: Vec<(KeyChord, ShortcutId)>,
    /// The chords as they resolve now, built-ins included: what `chord_of` answers.
    pub bindings: crate::shortcut::Bindings,
    pub unbind_shortcuts: Vec<ShortcutId>,
    /// Chords the app bound or released for the desktop since the last turn.
    pub hotkeys: Vec<(KeyChord, ShortcutId)>,
    pub unbind_hotkeys: Vec<ShortcutId>,
    /// Tray icons the runner created; the app addresses them by id.
    pub trays: Vec<Tray>,
    pub next_tray: Rc<Cell<u64>>,
    /// Icons the app asked for and changes to the ones that exist, in request order.
    pub new_trays: Vec<(TrayId, Icon)>,
    pub tray_ops: Vec<TrayOp>,
    /// A wake the app asked for; `None` inside means the deadline is cleared.
    pub deadline: Option<Option<std::time::Instant>>,
    /// Platform choosers the app started, and where their answers go.
    pub new_choosers: Vec<NewChooser>,
    pub renderer: RendererOptions,
    pub min_sizes: Vec<(WindowId, Option<(u32, u32)>)>,
    pub titles: Vec<(WindowId, String)>,
    /// The engine's own menu look, and whether the runner has yet to apply it.
    pub menu_style: Option<MenuStyle>,
    pub menu_changed: bool,
    /// The words of the engine's built-in text rows, and a pending change.
    pub text_menu_labels: Option<TextMenuLabels>,
    pub labels_changed: bool,
    /// The application API's style pass and root environment, shared with new windows.
    pub style_resolver: Option<Rc<crate::style_pass::CssStyleResolver>>,
    pub style_env: Option<Arc<ui_core::Env>>,
    pub signals: SharedSignals,
    pub system_theme: ThemeHandle,
    pub effective_theme: ThemeHandle,
    pub system_motion: Option<bool>,
    pub system_languages: Vec<String>,
    pub capabilities: Capabilities,
    /// The outputs as of this turn, for a context that has no host handle.
    pub outputs: Vec<OutputInfo>,
}

pub(crate) struct PendingWindow {
    pub id: WindowId,
    pub options: WindowOptions,
    pub factory: Option<crate::application::WindowFactory>,
}

/// One change to a tray icon that already exists, applied by the runner.
pub(crate) enum TrayOp {
    Icon(TrayId, Icon),
    Tooltip(TrayId, String),
    Menu(TrayId, Option<Menu>),
    Visible(TrayId, bool),
    Remove(TrayId),
}

impl TrayOp {
    pub(crate) fn id(&self) -> TrayId {
        match self {
            TrayOp::Icon(id, _)
            | TrayOp::Tooltip(id, _)
            | TrayOp::Menu(id, _)
            | TrayOp::Visible(id, _)
            | TrayOp::Remove(id) => *id,
        }
    }
}

/// A platform chooser the app started, with the one callback its answer may reach.
pub(crate) struct NewChooser {
    pub window: WindowId,
    pub request: ChooserRequest,
    pub done: Box<dyn FnOnce(ChooserAnswer)>,
}

impl Control {
    pub(crate) fn new(
        next_window: Rc<Cell<u64>>,
        next_tray: Rc<Cell<u64>>,
        capabilities: Capabilities,
        system_theme: ThemeHandle,
        system_motion: Option<bool>,
        system_languages: Vec<String>,
        options: &AppOptions,
        services: &Services,
    ) -> Self {
        let effective_theme = ThemeHandle::new(options.theme.resolve(system_theme.get()));
        let signals = ui_core::SignalStore::shared();
        let style_env = options.style_env.as_ref().map(|parent| {
            let mut properties = ui_core::Props::new();
            properties.set(ui_core::Signal::new(
                &signals,
                Id::str("host/theme"),
                || ui_core::view::ThemePreference::Light,
            ));
            properties.set(ui_core::Signal::new(
                &signals,
                Id::str("host/motion"),
                || ui_core::view::MotionPreference::Full,
            ));
            ui_core::Env::with_props(Some(Arc::clone(parent)), (), properties)
        });
        let mut bindings = crate::shortcut::Bindings::with_builtins();
        for (chord, id) in &options.shortcuts {
            bindings.bind(*chord, *id);
        }
        // Global hotkeys are not window bindings, but a label that names one still needs
        // its chord, and `chord_of` is where the app reads it.
        for (chord, id) in &options.hotkeys {
            bindings.bind(*chord, *id);
        }
        let mut control = Self {
            extensions: services.extensions.clone(),
            window_info: Default::default(),
            tasks: services.tasks.clone(),
            window_tasks: Default::default(),
            next_window,
            open: Default::default(),
            pending: Vec::new(),
            close: Vec::new(),
            frames: Vec::new(),
            pending_builds: Vec::new(),
            quit: false,
            theme: options.theme,
            motion: options.motion,
            languages: options.languages.clone(),
            stack: options.stack.clone(),
            font_stack: None,
            fonts: options.fonts.clone(),
            images: options.images.clone(),
            shortcuts: options.shortcuts.clone(),
            bindings,
            unbind_shortcuts: Vec::new(),
            hotkeys: Vec::new(),
            unbind_hotkeys: Vec::new(),
            trays: Vec::new(),
            next_tray,
            new_trays: Vec::new(),
            tray_ops: Vec::new(),
            deadline: None,
            new_choosers: Vec::new(),
            renderer: options.renderer,
            min_sizes: Vec::new(),
            titles: Vec::new(),
            menu_style: None,
            menu_changed: false,
            text_menu_labels: None,
            labels_changed: false,
            style_resolver: options.style_resolver.clone(),
            style_env,
            signals,
            system_theme,
            effective_theme,
            system_motion,
            system_languages,
            capabilities: capabilities_with_services(capabilities, services),
            outputs: Vec::new(),
        };
        control.refresh();
        control
    }

    /// Recompute what follows from the system's answers and the current policies.
    pub(crate) fn refresh(&mut self) {
        self.effective_theme
            .set(self.theme.resolve(self.system_theme.get()));
        if let Some(env) = &self.style_env {
            if let Some(signal) =
                env.own_property::<ui_core::Signal<ui_core::view::ThemePreference>>()
            {
                let preference = if self.effective_theme.get().is_dark(false) {
                    ui_core::view::ThemePreference::Dark
                } else {
                    ui_core::view::ThemePreference::Light
                };
                if signal.peek() != preference {
                    signal.set(preference);
                }
            }
            if let Some(signal) =
                env.own_property::<ui_core::Signal<ui_core::view::MotionPreference>>()
            {
                let preference = if self.reduced_motion() {
                    ui_core::view::MotionPreference::Reduced
                } else {
                    ui_core::view::MotionPreference::Full
                };
                if signal.peek() != preference {
                    signal.set(preference);
                }
            }
        }
    }

    pub(crate) fn reduced_motion(&self) -> bool {
        self.motion.resolve(self.system_motion)
    }

    pub(crate) fn languages(&self) -> Vec<String> {
        self.languages.resolve(&self.system_languages)
    }

    /// Reserve an id for `options` and queue the window for the runner.
    pub(crate) fn enqueue(&mut self, options: WindowOptions) -> WindowId {
        self.enqueue_with(options, |_| None)
    }

    pub(crate) fn enqueue_with(
        &mut self,
        options: WindowOptions,
        factory: impl FnOnce(WindowId) -> Option<crate::application::WindowFactory>,
    ) -> WindowId {
        let id = WindowId(self.next_window.get());
        self.next_window.set(id.0 + 1);
        self.open.insert(id);
        self.window_tasks
            .insert(id, ui_core::tasks::TaskOwner::new(&self.tasks));
        self.pending.push(PendingWindow {
            id,
            options,
            factory: factory(id),
        });
        id
    }
}

/// One window as the app sees it: read where it is, ask the loop for what it must do.
pub struct WindowCtx {
    id: WindowId,
    tasks: ui_core::TaskScope,
    size: (u32, u32),
    scale: f32,
    capabilities: Capabilities,
    control: Rc<std::cell::RefCell<Control>>,
}

impl WindowCtx {
    /// A typed service installed by a host extension.
    pub fn extension<Service: 'static>(&self) -> Option<Rc<Service>> {
        self.control.borrow().extensions.get::<Service>()
    }

    /// Local tasks cancelled when this window closes.
    pub fn tasks(&self) -> ui_core::TaskScope {
        self.tasks.clone()
    }

    pub(crate) fn new(
        id: WindowId,
        size: (u32, u32),
        scale: f32,
        control: Rc<std::cell::RefCell<Control>>,
    ) -> Self {
        let capabilities = control.borrow().capabilities;
        let tasks = control.borrow().window_tasks.get(&id).map_or_else(
            ui_core::TaskScope::default,
            ui_core::tasks::TaskOwner::scope,
        );
        Self {
            id,
            tasks,
            size,
            scale,
            capabilities,
            control,
        }
    }

    pub fn id(&self) -> WindowId {
        self.id
    }

    /// The client area in logical units.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    pub fn theme(&self) -> ThemePreference {
        self.control.borrow().effective_theme.get()
    }

    pub fn reduced_motion(&self) -> bool {
        self.control.borrow().reduced_motion()
    }

    pub fn languages(&self) -> Vec<String> {
        self.control.borrow().languages()
    }

    /// The process's signal store; a template app keeps its state here.
    pub fn signals(&self) -> SharedSignals {
        Rc::clone(&self.control.borrow().signals)
    }

    /// Open a window. It appears after this frame; its id is already reserved.
    pub fn open_window(&mut self, options: WindowOptions) -> WindowHandle {
        reserve_window(&self.control, options)
    }

    pub fn close(&mut self) {
        push_close(&self.control, self.id, CloseReason::Programmatic);
    }

    /// Invalidate component output and schedule this window.
    pub fn invalidate_build(&mut self) {
        self.control.borrow_mut().pending_builds.push(self.id);
    }

    pub fn request_frame(&mut self) {
        self.control.borrow_mut().frames.push(self.id);
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.control
            .borrow_mut()
            .titles
            .push((self.id, title.into()));
    }

    pub fn set_min_size(&mut self, size: Option<(u32, u32)>) {
        self.control.borrow_mut().min_sizes.push((self.id, size));
    }

    pub fn set_theme(&mut self, theme: ThemePolicy) {
        let mut control = self.control.borrow_mut();
        control.theme = theme;
        control.refresh();
        invalidate_build_all_windows(&mut control);
    }

    pub fn set_motion(&mut self, motion: MotionPolicy) {
        let mut control = self.control.borrow_mut();
        control.motion = motion;
        control.refresh();
        invalidate_build_all_windows(&mut control);
    }

    pub fn set_languages(&mut self, languages: LanguagePolicy) {
        let mut control = self.control.borrow_mut();
        control.languages = languages;
        publish_language(&mut control);
        invalidate_build_all_windows(&mut control);
    }

    /// Replace the fallback font stack; every window lays its text out again.
    pub fn set_font_stack(&mut self, families: &[&str]) {
        self.control.borrow_mut().font_stack = Some(
            families
                .iter()
                .map(|family| (*family).to_string())
                .collect(),
        );
    }

    /// Add a face under `name`; it is registered for every window before the next frame.
    pub fn register_font(&mut self, name: impl Into<String>, data: Arc<[u8]>) {
        self.control.borrow_mut().fonts.push(FontFace {
            name: name.into(),
            data,
        });
    }

    /// Add a texture before the next frame.
    pub fn register_image(&mut self, image: ImageEntry) {
        self.control.borrow_mut().images.push(image);
    }

    pub fn bind_shortcut(&mut self, chord: KeyChord, id: ShortcutId) {
        let mut control = self.control.borrow_mut();
        control.shortcuts.push((chord, id));
        control.bindings.bind(chord, id);
    }

    pub fn unbind_shortcut(&mut self, id: ShortcutId) {
        let mut control = self.control.borrow_mut();
        control.unbind_shortcuts.push(id);
        control.bindings.unbind(id);
    }

    /// The chord `id` answers right now, built-ins included.
    pub fn chord_of(&self, id: ShortcutId) -> Option<KeyChord> {
        self.control.borrow().bindings.chord_of(id)
    }
}

/// The process as a callback sees it: services, windows and the policies in force.
#[derive(Clone)]
pub struct AppCtx {
    services: Services,
    control: Rc<std::cell::RefCell<Control>>,
}

impl AppCtx {
    pub(crate) fn control(&self) -> &Rc<RefCell<Control>> {
        &self.control
    }
    /// Process-owned local tasks. Pending tasks do not keep the process alive.
    pub fn tasks(&self) -> ui_core::TaskScope {
        self.services.tasks.clone()
    }

    pub(crate) fn new(services: Services, control: Rc<std::cell::RefCell<Control>>) -> Self {
        Self { services, control }
    }

    /// Open a window; its id is reserved now and it appears after this turn.
    pub fn open_window(&mut self, options: WindowOptions) -> WindowHandle {
        reserve_window(&self.control, options)
    }

    /// A handle to `id` while it is open.
    pub fn window(&self, id: WindowId) -> Option<WindowHandle> {
        if self.control.borrow().open.contains(&id) {
            Some(WindowHandle {
                id,
                tasks: self.control.borrow().window_tasks.get(&id).map_or_else(
                    ui_core::TaskScope::default,
                    ui_core::tasks::TaskOwner::scope,
                ),
                control: Rc::clone(&self.control),
            })
        } else {
            None
        }
    }

    pub fn windows(&self) -> Vec<WindowId> {
        let mut windows: Vec<WindowId> = self.control.borrow().open.iter().copied().collect();
        windows.sort();
        windows
    }

    pub fn close(&mut self, id: WindowId) {
        push_close(&self.control, id, CloseReason::Programmatic);
    }

    /// Invalidate component output and schedule the window.
    pub fn invalidate_build(&mut self, id: WindowId) {
        self.control.borrow_mut().pending_builds.push(id);
    }

    pub fn request_frame(&mut self, id: WindowId) {
        self.control.borrow_mut().frames.push(id);
    }

    /// Wake the loop at `at` even when nothing arrives; `None` clears the deadline.
    ///
    /// A process with no window has nothing else to turn it: a tray app's periodic work
    /// rides this, and so does the probe that has to end by itself.
    pub fn set_deadline(&mut self, at: Option<std::time::Instant>) {
        self.control.borrow_mut().deadline = Some(at);
    }

    /// Start the platform's own file chooser for `parent`; `done` gets its one answer on
    /// the loop's thread. A platform that refuses to start one answers at once with that
    /// error, so a caller can fall back to a drawn picker.
    pub fn choose_native(
        &mut self,
        parent: WindowId,
        request: ChooserRequest,
        done: impl FnOnce(ChooserAnswer) + 'static,
    ) {
        self.control.borrow_mut().new_choosers.push(NewChooser {
            window: parent,
            request,
            done: Box::new(done),
        });
    }

    pub fn quit(&mut self) {
        self.control.borrow_mut().quit = true;
    }

    pub fn theme(&self) -> ThemePreference {
        self.control.borrow().effective_theme.get()
    }

    pub fn reduced_motion(&self) -> bool {
        self.control.borrow().reduced_motion()
    }

    pub fn languages(&self) -> Vec<String> {
        self.control.borrow().languages()
    }

    pub fn set_theme(&mut self, theme: ThemePolicy) {
        let mut control = self.control.borrow_mut();
        control.theme = theme;
        control.refresh();
        invalidate_build_all_windows(&mut control);
    }

    pub fn set_motion(&mut self, motion: MotionPolicy) {
        let mut control = self.control.borrow_mut();
        control.motion = motion;
        control.refresh();
        invalidate_build_all_windows(&mut control);
    }

    pub fn set_languages(&mut self, languages: LanguagePolicy) {
        let mut control = self.control.borrow_mut();
        control.languages = languages;
        publish_language(&mut control);
        invalidate_build_all_windows(&mut control);
    }

    pub fn set_font_stack(&mut self, families: &[&str]) {
        self.control.borrow_mut().font_stack = Some(
            families
                .iter()
                .map(|family| (*family).to_string())
                .collect(),
        );
    }

    pub fn register_font(&mut self, name: impl Into<String>, data: Arc<[u8]>) {
        self.control.borrow_mut().fonts.push(FontFace {
            name: name.into(),
            data,
        });
    }

    pub fn register_image(&mut self, image: ImageEntry) {
        self.control.borrow_mut().images.push(image);
    }

    pub fn bind_shortcut(&mut self, chord: KeyChord, id: ShortcutId) {
        let mut control = self.control.borrow_mut();
        control.shortcuts.push((chord, id));
        control.bindings.bind(chord, id);
    }

    pub fn unbind_shortcut(&mut self, id: ShortcutId) {
        let mut control = self.control.borrow_mut();
        control.unbind_shortcuts.push(id);
        control.bindings.unbind(id);
    }

    /// The chord `id` answers right now, built-ins included.
    pub fn chord_of(&self, id: ShortcutId) -> Option<KeyChord> {
        self.control.borrow().bindings.chord_of(id)
    }

    /// Bind a chord the desktop delivers while no window has focus.
    ///
    /// The platform is told on the next turn; a refusal is logged, because a chord another
    /// process already holds is not a reason to end this one.
    pub fn bind_hotkey(&mut self, chord: KeyChord, id: ShortcutId) {
        self.control.borrow_mut().hotkeys.push((chord, id));
    }

    pub fn unbind_hotkey(&mut self, id: ShortcutId) {
        self.control.borrow_mut().unbind_hotkeys.push(id);
    }

    /// Add an icon to the notification area; it exists after this turn and reports through
    /// `App::tray`. The platform's refusal is logged, and `is_open` answers false.
    pub fn add_tray(&mut self, icon: Icon) -> TrayHandle {
        let id = {
            let control = self.control.borrow();
            let id = TrayId::from_u64(control.next_tray.get());
            control.next_tray.set(id.as_u64() + 1);
            id
        };
        self.control.borrow_mut().new_trays.push((id, icon));
        TrayHandle {
            id,
            control: Rc::clone(&self.control),
        }
    }

    pub fn set_menu_style(&mut self, style: MenuStyle) {
        let mut control = self.control.borrow_mut();
        control.menu_style = Some(style);
        control.menu_changed = true;
    }

    pub fn set_text_menu_labels(&mut self, labels: Option<TextMenuLabels>) {
        let mut control = self.control.borrow_mut();
        control.text_menu_labels = labels;
        control.labels_changed = true;
    }

    /// The process's signal store; a template app keeps its state here.
    pub fn signals(&self) -> SharedSignals {
        Rc::clone(&self.control.borrow().signals)
    }

    pub fn capabilities(&self) -> Capabilities {
        self.control.borrow().capabilities
    }

    pub fn outputs(&self) -> Vec<OutputInfo> {
        self.control.borrow().outputs.clone()
    }

    /// A typed service installed by a host extension.
    pub fn extension<Service: 'static>(&self) -> Option<Rc<Service>> {
        self.services.extensions.get::<Service>()
    }

    pub fn jobs(&self) -> Jobs {
        self.services.jobs.clone()
    }

    pub fn thumbnails(&self) -> Option<Thumbnails> {
        self.services.thumbnails.clone()
    }

    pub fn file_icons(&self) -> Option<FileIcons> {
        self.services.file_icons.clone()
    }

    pub fn listings(&self) -> Option<Listings> {
        self.services.listings.clone()
    }

    pub fn file_operations(&self) -> Option<FileOperations> {
        self.services.file_operations.clone()
    }

    pub fn shell_menu(&self) -> Option<Arc<dyn ShellMenuHost>> {
        self.services.shell_menu.clone()
    }

    pub fn searches(&self) -> Option<Searches> {
        self.services.searches.clone()
    }

    pub fn watches(&self) -> Option<Watches> {
        self.services.watches.clone()
    }

    pub fn volumes(&self) -> Option<Volumes> {
        self.services.volumes.clone()
    }

    pub fn places(&self) -> &[Place] {
        &self.services.places
    }

    pub fn devices(&self) -> &[Device] {
        &self.services.devices
    }
}

/// A window the app can act on without holding the loop.
#[derive(Clone)]
pub struct WindowHandle {
    id: WindowId,
    tasks: ui_core::TaskScope,
    control: Rc<std::cell::RefCell<Control>>,
}

impl WindowHandle {
    /// Local tasks cancelled when the reserved window closes or fails to open.
    pub fn tasks(&self) -> ui_core::TaskScope {
        self.tasks.clone()
    }

    pub fn id(&self) -> WindowId {
        self.id
    }

    pub fn is_open(&self) -> bool {
        self.control.borrow().open.contains(&self.id)
    }

    pub fn close(&self) {
        push_close(&self.control, self.id, CloseReason::Programmatic);
    }

    /// Invalidate component output and schedule this window.
    pub fn invalidate_build(&self) {
        self.control.borrow_mut().pending_builds.push(self.id);
    }

    pub fn request_frame(&self) {
        self.control.borrow_mut().frames.push(self.id);
    }

    pub fn set_title(&self, title: impl Into<String>) {
        self.control
            .borrow_mut()
            .titles
            .push((self.id, title.into()));
    }

    pub fn set_min_size(&self, size: Option<(u32, u32)>) {
        self.control.borrow_mut().min_sizes.push((self.id, size));
    }
}

/// An icon in the notification area, as the app holds it.
///
/// Requests are applied between turns, so the handle cannot say whether the platform took
/// one: a refused picture is logged and the icon keeps the one it had.
#[derive(Clone)]
pub struct TrayHandle {
    id: TrayId,
    control: Rc<RefCell<Control>>,
}

impl TrayHandle {
    pub fn id(&self) -> TrayId {
        self.id
    }

    /// Whether the runner has an icon under this id.
    pub fn is_open(&self) -> bool {
        self.control
            .borrow()
            .trays
            .iter()
            .any(|tray| tray.id() == self.id)
    }

    pub fn set_icon(&self, icon: Icon) {
        self.control
            .borrow_mut()
            .tray_ops
            .push(TrayOp::Icon(self.id, icon));
    }

    pub fn set_tooltip(&self, tooltip: impl Into<String>) {
        self.control
            .borrow_mut()
            .tray_ops
            .push(TrayOp::Tooltip(self.id, tooltip.into()));
    }

    pub fn set_menu(&self, menu: Option<Menu>) {
        self.control
            .borrow_mut()
            .tray_ops
            .push(TrayOp::Menu(self.id, menu));
    }

    pub fn set_visible(&self, visible: bool) {
        self.control
            .borrow_mut()
            .tray_ops
            .push(TrayOp::Visible(self.id, visible));
    }

    /// Take the icon out of the notification area.
    pub fn remove(&self) {
        self.control
            .borrow_mut()
            .tray_ops
            .push(TrayOp::Remove(self.id));
    }
}

fn reserve_window(
    control: &Rc<std::cell::RefCell<Control>>,
    options: WindowOptions,
) -> WindowHandle {
    let id = control.borrow_mut().enqueue(options);
    WindowHandle {
        id,
        tasks: control.borrow().window_tasks.get(&id).map_or_else(
            ui_core::TaskScope::default,
            ui_core::tasks::TaskOwner::scope,
        ),
        control: Rc::clone(control),
    }
}

fn push_close(control: &Rc<std::cell::RefCell<Control>>, id: WindowId, reason: CloseReason) {
    let mut control = control.borrow_mut();
    if let Some(owner) = control.window_tasks.get(&id) {
        owner.revoke();
    }
    control.close.push((id, reason));
}

/// Apply the language policy to the installed catalog and wake translating scopes.
///
/// The style environment is built by the host and holds a live translation source.
/// A source that cannot switch (or is absent) keeps the old catalog, so this only
/// publishes a new revision and advances the dependency signal when one exists.
fn publish_language(control: &mut Control) {
    let fixed = match &control.languages {
        LanguagePolicy::System => None,
        LanguagePolicy::Fixed(tags) => Some(tags.clone()),
    };
    let source = control
        .style_env
        .as_ref()
        .and_then(|env| env.property::<Arc<dyn ui_core::TranslationSource>>())
        .cloned();
    let Some(source) = source else {
        return;
    };
    let before = source.revision();
    if let Err(error) = source.set_languages(fixed.as_deref()) {
        log::warn!("ui-platform: the language catalog did not change: {error}");
    }
    if source.revision() != before {
        let signal = ui_core::reactive::signal::Signal::<()>::new(
            &control.signals,
            ui_core::reactive::signal::translation_signal_id(),
            || (),
        );
        signal.update(|_| {});
    }
}

fn invalidate_build_all_windows(control: &mut Control) {
    control.pending_builds.extend(control.open.iter().copied());
}

fn capabilities_with_services(mut capabilities: Capabilities, services: &Services) -> Capabilities {
    capabilities.thumbnails &= services.thumbnails.is_some();
    capabilities.file_icons &= services.file_icons.is_some();
    capabilities.listings &= services.listings.is_some();
    capabilities.file_operations &= services.file_operations.is_some();
    capabilities.shell_menu &= services.shell_menu.is_some();
    capabilities.searches &= services.searches.is_some();
    capabilities.watches &= services.watches.is_some();
    capabilities.volumes &= services.volumes.is_some();
    capabilities
}
