//! Process coordination and independently initialized retained windows.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll, Waker};

use ui_core::{
    AnimStore, Cx, Memo, Signal, SpawnError, TaskHandle, TaskScope,
    view::{LanguagePreference, MotionPreference, ThemePreference, View},
};

use crate::app::{AppCtx, AppOptions, CloseReason, Control, WindowId, WindowOptions};
use crate::retained_root::RetainedRoot;

#[derive(Debug)]
pub enum Error {
    Host(String),
    Window(WindowOpenError),
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Host(message)
    }
}

impl From<WindowOpenError> for Error {
    fn from(error: WindowOpenError) -> Self {
        Self::Window(error)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Host(message) => formatter.write_str(message),
            Self::Window(error) => formatter.write_str(&error.to_string()),
        }
    }
}

impl std::error::Error for Error {}

/// Optional process coordination; each window owns its own root.
pub trait Application: 'static {
    fn window_closed(&mut self, _window: WindowId, _reason: CloseReason, _cx: &mut AppCx<'_>) {}
    fn quit(&mut self, _cx: &mut AppCx<'_>) {}
    fn hotkey(&mut self, _id: ui_core::ShortcutId, _cx: &mut AppCx<'_>) -> bool {
        false
    }
    fn tray(
        &mut self,
        _id: crate::tray::TrayId,
        _event: crate::tray::TrayEvent,
        _cx: &mut AppCx<'_>,
    ) {
    }
    fn message(&mut self, _bytes: &[u8], _reply: &mut dyn crate::ipc::Reply, _cx: &mut AppCx<'_>) {}
}

pub struct AppCx<'context> {
    context: &'context mut AppCtx,
}

impl<'context> AppCx<'context> {
    pub(crate) fn new(context: &'context mut AppCtx) -> Self {
        Self { context }
    }

    pub fn tasks(&self) -> TaskScope {
        self.context.tasks()
    }

    /// A process-scope signal: its value survives any one window.
    pub fn signal<Value: 'static>(&self, value: Value) -> Signal<Value> {
        let signals = self.context.signals();
        let key = ui_core::Id::of((
            "process-signal",
            signals.borrow().len(),
            std::any::TypeId::of::<Value>(),
        ));
        Signal::new(&signals, key, move || value)
    }

    /// A process-scope memo. Dependencies are tracked like component-local memos.
    pub fn memo<Value: Clone + PartialEq + 'static>(
        &self,
        compute: impl Fn() -> Value + 'static,
    ) -> Memo<Value> {
        let signals = self.context.signals();
        let key = ui_core::Id::of((
            "process-memo",
            signals.borrow().len(),
            std::any::TypeId::of::<Value>(),
        ));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(&mut anim, 0, 0, 0, 0.0, 0.0, 1.0, None);
        cx.attach_signals(signals);
        cx.memo(key, compute)
    }

    pub fn open_window<Root: Into<View> + 'static>(
        &mut self,
        options: WindowOptions,
        build: impl FnOnce(&mut WindowCx<'_>) -> Root + 'static,
    ) -> WindowOpen {
        let control = self.context.control();
        let state = Rc::new(RefCell::new(OpenState::default()));
        let operation = Rc::new(OpenOperation {
            state: Rc::clone(&state),
        });
        let weak = Rc::downgrade(control);
        let id = control.borrow_mut().enqueue_with(options, move |id| {
            Some(WindowFactory {
                build: Box::new(move |cx| build(cx).into()),
                operation,
                handle: WindowHandle { id, control: weak },
            })
        });
        WindowOpen {
            state,
            control: Rc::downgrade(control),
            id,
        }
    }

    pub fn windows(&self) -> Vec<WindowId> {
        let control = self.context.control().borrow();
        let mut windows: Vec<_> = control.window_info.keys().copied().collect();
        windows.sort();
        windows
    }

    pub fn quit(&mut self) {
        self.context.quit();
    }

    pub fn close(&mut self, window: WindowId) {
        self.context.close(window);
    }

    /// Invalidate component output and schedule the window.
    pub fn invalidate_build(&mut self, window: WindowId) {
        self.context.invalidate_build(window);
    }

    pub fn request_frame(&mut self, window: WindowId) {
        self.context.request_frame(window);
    }

    pub fn set_deadline(&mut self, at: Option<std::time::Instant>) {
        self.context.set_deadline(at);
    }

    pub fn theme(&self) -> crate::theme::ThemePreference {
        self.context.theme()
    }

    pub fn reduced_motion(&self) -> bool {
        self.context.reduced_motion()
    }

    pub fn languages(&self) -> Vec<String> {
        self.context.languages()
    }

    pub fn set_theme(&mut self, theme: crate::app::ThemePolicy) {
        self.context.set_theme(theme);
    }

    pub fn set_motion(&mut self, motion: crate::app::MotionPolicy) {
        self.context.set_motion(motion);
    }

    pub fn set_languages(&mut self, languages: crate::app::LanguagePolicy) {
        self.context.set_languages(languages);
    }

    pub fn set_font_stack(&mut self, families: &[&str]) {
        self.context.set_font_stack(families);
    }

    pub fn register_font(&mut self, name: impl Into<String>, data: std::sync::Arc<[u8]>) {
        self.context.register_font(name, data);
    }

    pub fn register_image(&mut self, image: ui_core::render::draw::ImageEntry) {
        self.context.register_image(image);
    }

    pub fn bind_shortcut(
        &mut self,
        chord: ui_core::input::shortcut::KeyChord,
        id: ui_core::ShortcutId,
    ) {
        self.context.bind_shortcut(chord, id);
    }

    pub fn unbind_shortcut(&mut self, id: ui_core::ShortcutId) {
        self.context.unbind_shortcut(id);
    }

    pub fn chord_of(&self, id: ui_core::ShortcutId) -> Option<ui_core::input::shortcut::KeyChord> {
        self.context.chord_of(id)
    }

    pub fn bind_hotkey(
        &mut self,
        chord: ui_core::input::shortcut::KeyChord,
        id: ui_core::ShortcutId,
    ) {
        self.context.bind_hotkey(chord, id);
    }

    pub fn unbind_hotkey(&mut self, id: ui_core::ShortcutId) {
        self.context.unbind_hotkey(id);
    }

    pub fn add_tray(&mut self, icon: crate::tray::Icon) -> crate::app::TrayHandle {
        self.context.add_tray(icon)
    }

    pub fn set_menu_style(&mut self, style: crate::menu::MenuStyle) {
        self.context.set_menu_style(style);
    }

    pub fn set_text_menu_labels(&mut self, labels: Option<crate::menu::TextMenuLabels>) {
        self.context.set_text_menu_labels(labels);
    }

    pub fn capabilities(&self) -> crate::app::Capabilities {
        self.context.capabilities()
    }

    pub fn outputs(&self) -> Vec<crate::output::OutputInfo> {
        self.context.outputs()
    }

    pub fn choose_native(
        &mut self,
        parent: WindowId,
        request: crate::chooser::ChooserRequest,
        done: impl FnOnce(crate::chooser::ChooserAnswer) + 'static,
    ) {
        self.context.choose_native(parent, request, done);
    }

    /// A typed service installed by a host extension.
    pub fn extension<Service: 'static>(&self) -> Option<Rc<Service>> {
        self.context.extension::<Service>()
    }

    pub fn jobs(&self) -> crate::jobs::Jobs {
        self.context.jobs()
    }

    pub fn thumbnails(&self) -> Option<crate::thumbnails::Thumbnails> {
        self.context.thumbnails()
    }

    pub fn file_icons(&self) -> Option<crate::file_icons::FileIcons> {
        self.context.file_icons()
    }

    pub fn listings(&self) -> Option<crate::listing::Listings> {
        self.context.listings()
    }

    pub fn file_operations(&self) -> Option<crate::file_operation::FileOperations> {
        self.context.file_operations()
    }

    pub fn shell_menu(&self) -> Option<std::sync::Arc<dyn crate::shell_menu::ShellMenuHost>> {
        self.context.shell_menu()
    }

    pub fn searches(&self) -> Option<crate::search::Searches> {
        self.context.searches()
    }

    pub fn watches(&self) -> Option<crate::watch::Watches> {
        self.context.watches()
    }

    pub fn volumes(&self) -> Option<crate::volumes::Volumes> {
        self.context.volumes()
    }

    pub fn places(&self) -> &[crate::places::Place] {
        self.context.places()
    }

    pub fn devices(&self) -> &[crate::places::Device] {
        self.context.devices()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowInfo {
    pub size: ui_core::Size,
    pub scale: f32,
}

/// Why a window is asking to close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseRequest {
    reason: CloseReason,
}

impl CloseRequest {
    pub(crate) fn new(reason: CloseReason) -> Self {
        Self { reason }
    }

    /// The request's origin: the user or window manager, or the application itself.
    pub fn reason(self) -> CloseReason {
        self.reason
    }
}

/// What an author's close hook decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseDecision {
    Accept,
    Cancel,
}

pub(crate) type CloseHook = Box<dyn FnMut(&CloseRequest, &mut WindowCx<'_>) -> CloseDecision>;

/// The retained window state a close hook may inspect after its factory has returned.
pub(crate) struct CloseContext {
    handle: WindowHandle,
    info: WindowInfo,
    signals: ui_core::SharedSignals,
    theme: ThemePreference,
    motion: MotionPreference,
    language: LanguagePreference,
    close: Rc<RefCell<Option<CloseHook>>>,
}

impl CloseContext {
    pub(crate) fn negotiate(&self, request: &CloseRequest) -> CloseDecision {
        let mut hook = match self.close.borrow_mut().take() {
            Some(hook) => hook,
            None => return CloseDecision::Accept,
        };
        let info = self.handle.info().unwrap_or(self.info);
        let mut window = WindowCx {
            handle: self.handle.clone(),
            info,
            signals: &self.signals,
            theme: self.theme,
            motion: self.motion,
            language: self.language.clone(),
            close: Rc::clone(&self.close),
        };
        let decision = hook(request, &mut window);
        let mut slot = self.close.borrow_mut();
        if slot.is_none() {
            *slot = Some(hook);
        }
        decision
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowError {
    Closed,
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("window is closed")
    }
}

impl std::error::Error for WindowError {}

#[derive(Clone)]
pub struct WindowHandle {
    id: WindowId,
    control: Weak<RefCell<Control>>,
}

impl WindowHandle {
    pub fn id(&self) -> WindowId {
        self.id
    }

    pub fn info(&self) -> Result<WindowInfo, WindowError> {
        let control = self.control.upgrade().ok_or(WindowError::Closed)?;
        let info = control.borrow().window_info.get(&self.id).copied();
        info.ok_or(WindowError::Closed)
    }

    pub fn tasks(&self) -> TaskScope {
        self.control
            .upgrade()
            .and_then(|control| {
                control
                    .borrow()
                    .window_tasks
                    .get(&self.id)
                    .map(ui_core::tasks::TaskOwner::scope)
            })
            .unwrap_or_default()
    }
}

pub struct WindowCx<'context> {
    handle: WindowHandle,
    info: WindowInfo,
    signals: &'context ui_core::SharedSignals,
    theme: ThemePreference,
    motion: MotionPreference,
    language: LanguagePreference,
    close: Rc<RefCell<Option<CloseHook>>>,
}

impl WindowCx<'_> {
    /// A typed service installed by a host extension.
    pub fn extension<Service: 'static>(&self) -> Option<Rc<Service>> {
        self.handle
            .control
            .upgrade()?
            .borrow()
            .extensions
            .get::<Service>()
    }

    pub fn id(&self) -> WindowId {
        self.handle.id()
    }

    pub fn info(&self) -> WindowInfo {
        self.info
    }

    pub fn handle(&self) -> WindowHandle {
        self.handle.clone()
    }

    pub fn tasks(&self) -> TaskScope {
        self.handle.tasks()
    }

    pub fn signals(&self) -> ui_core::SharedSignals {
        Rc::clone(self.signals)
    }

    pub fn spawn(
        &mut self,
        future: impl Future<Output = ()> + 'static,
    ) -> Result<TaskHandle, SpawnError> {
        self.tasks().spawn(future)
    }

    pub fn memo<Value: Clone + PartialEq + 'static>(
        &self,
        compute: impl Fn() -> Value + 'static,
    ) -> Memo<Value> {
        let key = ui_core::Id::of((
            "window-memo",
            self.id().value(),
            self.signals.borrow().len(),
            std::any::TypeId::of::<Value>(),
        ));
        let mut anim = AnimStore::new();
        let mut cx = Cx::new(
            &mut anim,
            0,
            self.info.size.w as u32,
            self.info.size.h as u32,
            0.0,
            0.0,
            self.info.scale,
            None,
        );
        cx.attach_signals(std::rc::Rc::clone(self.signals));
        cx.memo(key, compute)
    }

    pub fn theme(&self) -> ThemePreference {
        // A window's startup snapshot: established before its factory runs and refreshed
        // only by a later explicitly reactive read.
        self.theme
    }

    pub fn motion(&self) -> MotionPreference {
        self.motion
    }

    pub fn language(&self) -> LanguagePreference {
        self.language.clone()
    }

    pub fn signal<Value: 'static>(&self, value: Value) -> Signal<Value> {
        let id = ui_core::Id::of((
            "window-signal",
            self.id().value(),
            self.signals.borrow().len(),
        ));
        Signal::new(self.signals, id, move || value)
    }

    /// Negotiate a close request instead of accepting it immediately.
    ///
    /// Register during the one-time factory. A later normal close request calls the hook
    /// once; returning [`CloseDecision::Cancel`] leaves the window open.
    pub fn on_close_requested(
        &mut self,
        requested: impl Fn(&CloseRequest, &mut WindowCx<'_>) -> CloseDecision + 'static,
    ) {
        *self.close.borrow_mut() = Some(Box::new(requested));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowOpenError {
    Cancelled,
    RuntimeClosed,
    ParentClosed,
    Platform(String),
}

impl std::fmt::Display for WindowOpenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("window opening cancelled"),
            Self::RuntimeClosed => formatter.write_str("window runtime closed before mounting"),
            Self::ParentClosed => formatter.write_str("window parent is closed"),
            Self::Platform(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for WindowOpenError {}

#[derive(Default)]
struct OpenState {
    result: Option<Result<WindowHandle, WindowOpenError>>,
    cancelled: bool,
    observed: bool,
    waker: Option<Waker>,
}

impl Drop for OpenState {
    fn drop(&mut self) {
        if !self.observed
            && let Some(Err(error)) = &self.result
        {
            if *error != WindowOpenError::Cancelled {
                log::warn!("unobserved window opening failure: {error}");
            }
        }
    }
}

/// Observes eagerly queued creation. Dropping this observer does not cancel it.
pub struct WindowOpen {
    state: Rc<RefCell<OpenState>>,
    control: Weak<RefCell<Control>>,
    id: WindowId,
}

impl WindowOpen {
    /// The id the queued window was given, available before it is created.
    pub fn id(&self) -> WindowId {
        self.id
    }

    pub fn cancel(&self) {
        let waker = {
            let mut state = self.state.borrow_mut();
            if state.result.is_some() {
                return;
            }
            state.cancelled = true;
            state.result = Some(Err(WindowOpenError::Cancelled));
            state.waker.take()
        };
        if let Some(control) = self.control.upgrade() {
            control
                .borrow_mut()
                .close
                .push((self.id, CloseReason::Programmatic));
        }
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    pub fn try_result(&self) -> Option<Result<WindowHandle, WindowOpenError>> {
        let mut state = self.state.borrow_mut();
        let result = state.result.clone()?;
        state.observed = true;
        Some(result)
    }
}

impl Future for WindowOpen {
    type Output = Result<WindowHandle, WindowOpenError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.state.borrow_mut();
        if let Some(result) = state.result.clone() {
            state.observed = true;
            Poll::Ready(result)
        } else {
            state.waker = Some(context.waker().clone());
            Poll::Pending
        }
    }
}

pub(crate) struct OpenOperation {
    state: Rc<RefCell<OpenState>>,
}

impl OpenOperation {
    pub(crate) fn fail(&self, error: WindowOpenError) {
        self.complete(Err(error));
    }

    fn cancelled(&self) -> bool {
        self.state.borrow().cancelled
    }

    fn complete(&self, result: Result<WindowHandle, WindowOpenError>) {
        let waker = {
            let mut state = self.state.borrow_mut();
            if state.result.is_some() {
                return;
            }
            state.result = Some(result);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Drop for OpenOperation {
    fn drop(&mut self) {
        self.complete(Err(WindowOpenError::RuntimeClosed));
    }
}

pub(crate) struct WindowFactory {
    build: Box<dyn FnOnce(&mut WindowCx<'_>) -> View>,
    operation: Rc<OpenOperation>,
    handle: WindowHandle,
}

impl WindowFactory {
    pub(crate) fn observer(&self) -> Rc<OpenOperation> {
        Rc::clone(&self.operation)
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.operation.cancelled()
    }

    pub(crate) fn fail(self, error: WindowOpenError) {
        self.operation.complete(Err(error));
    }

    pub(crate) fn into_root(self) -> RetainedRoot {
        let operation = Rc::clone(&self.operation);
        let handle = self.handle.clone();
        let control = handle.control.upgrade();
        let signals = control
            .as_ref()
            .map(|control| Rc::clone(&control.borrow().signals));
        let preferences = control.as_ref().map(|control| {
            let control = control.borrow();
            let theme = match control.effective_theme.get() {
                crate::theme::ThemePreference::PreferDark => ThemePreference::Dark,
                crate::theme::ThemePreference::PreferLight => ThemePreference::Light,
                crate::theme::ThemePreference::NoPreference => ThemePreference::System,
            };
            let motion = match control.motion {
                crate::app::MotionPolicy::FollowSystem if control.reduced_motion() => {
                    MotionPreference::Reduced
                }
                crate::app::MotionPolicy::FollowSystem => MotionPreference::System,
                crate::app::MotionPolicy::Full => MotionPreference::Full,
                crate::app::MotionPolicy::Reduced => MotionPreference::Reduced,
            };
            let language = match &control.languages {
                crate::app::LanguagePolicy::System => LanguagePreference::System,
                crate::app::LanguagePolicy::Fixed(tags) => LanguagePreference::Fixed(tags.clone()),
            };
            (theme, motion, language)
        });
        let close_signals = signals.clone();
        let close_preferences = preferences.clone().unwrap_or((
            ThemePreference::System,
            MotionPreference::System,
            LanguagePreference::System,
        ));
        let close = Rc::new(RefCell::new(None));
        let window_close = Rc::clone(&close);
        let root = RetainedRoot::from(move |cx: &mut ui_core::Cx<'_>| {
            if operation.cancelled() {
                operation.complete(Err(WindowOpenError::Cancelled));
                if let Some(control) = handle.control.upgrade() {
                    control
                        .borrow_mut()
                        .close
                        .push((handle.id, CloseReason::Programmatic));
                }
                return View::empty();
            }
            let Some(signals) = signals else {
                operation.complete(Err(WindowOpenError::RuntimeClosed));
                return View::empty();
            };
            let (theme, motion, language) = preferences.clone().unwrap_or((
                ThemePreference::System,
                MotionPreference::System,
                LanguagePreference::System,
            ));
            let mut window = WindowCx {
                handle,
                info: WindowInfo {
                    size: ui_core::Size::new(cx.width() as f32, cx.height() as f32),
                    scale: cx.scale(),
                },
                signals: &signals,
                theme,
                motion,
                language,
                close: Rc::clone(&window_close),
            };
            (self.build)(&mut window)
        });
        let close_handle = self.handle.clone();
        let root = root.with_commit(move |info| {
            if !self.operation.cancelled() {
                if let Some(control) = self.handle.control.upgrade() {
                    if !control.borrow().open.contains(&self.handle.id) {
                        self.operation.complete(Err(WindowOpenError::RuntimeClosed));
                        return;
                    }
                    control
                        .borrow_mut()
                        .window_info
                        .insert(self.handle.id, info);
                    self.operation.complete(Ok(self.handle.clone()));
                }
            }
        });
        let Some(signals) = close_signals else {
            return root;
        };
        let (theme, motion, language) = close_preferences;
        root.with_close(CloseContext {
            handle: close_handle,
            info: WindowInfo {
                size: ui_core::Size::new(0.0, 0.0),
                scale: 1.0,
            },
            signals,
            theme,
            motion,
            language,
            close,
        })
    }
}

pub(crate) struct Coordinator<Process>(pub Process);

impl<Process: Application> crate::runner::Process for Coordinator<Process> {
    fn window_closed(&mut self, window: WindowId, reason: CloseReason, cx: &mut AppCtx) {
        let mounted = cx
            .control()
            .borrow_mut()
            .window_info
            .remove(&window)
            .is_some();
        if mounted {
            self.0.window_closed(window, reason, &mut AppCx::new(cx));
        }
    }

    fn quit(&mut self, cx: &mut AppCtx) {
        self.0.quit(&mut AppCx::new(cx));
    }

    fn hotkey(&mut self, id: ui_core::ShortcutId, cx: &mut AppCtx) {
        self.0.hotkey(id, &mut AppCx::new(cx));
    }
    fn tray(&mut self, id: crate::tray::TrayId, event: crate::tray::TrayEvent, cx: &mut AppCtx) {
        self.0.tray(id, event, &mut AppCx::new(cx));
    }
    fn message(&mut self, bytes: &[u8], reply: &mut dyn crate::ipc::Reply, cx: &mut AppCtx) {
        self.0.message(bytes, reply, &mut AppCx::new(cx));
    }
}

/// Runs retained windows on a caller-supplied backend, using the shared host loop.
pub fn run<Process: Application>(
    backend: Box<dyn crate::host::Backend>,
    options: AppOptions,
    boot: impl FnOnce(&mut AppCx<'_>) -> Result<Process, Error>,
) -> Result<(), Error> {
    if options.window.is_some() {
        return Err(Error::Host(
            "retained process windows require open_window with a root factory".into(),
        ));
    }
    crate::runner::run_process(backend, options, |cx| {
        boot(&mut AppCx::new(cx)).map(Coordinator)
    })
}

#[cfg(test)]
mod tests;
