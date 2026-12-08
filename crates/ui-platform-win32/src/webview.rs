//! Optional WebView2 visual hosting for Win32 surfaces.

use std::cell::{Cell, RefCell};
use std::ffi::{OsString, c_void};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::task::{Poll, Waker};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ui_core::foundation::collections::{FastMap, FastSet};
use ui_core::menu::MenuItem;
use ui_core::{CursorShape, Id, Point};
use ui_webview::{
    ContextMenuRequest, CookieCapabilities, CookieFilter, CookieSameSite, CookieSetRequest,
    DialogCapabilities, DialogRequest, ImeCapabilities, JavascriptDialogKind,
    JavascriptDialogRequest, JavascriptDialogResponse, KeyboardCapabilities, KeyboardDelivery,
    PendingWebViewOperations, PendingWebViewRequests, PermissionRequest, PopupDisposition,
    PopupRequest, WebView, WebViewButton, WebViewCapabilities, WebViewCarrier,
    WebViewContextMenuMode, WebViewCookie, WebViewCursor, WebViewCursorImage, WebViewEdit,
    WebViewError, WebViewEvent, WebViewEventQueue, WebViewFrame, WebViewHost, WebViewId,
    WebViewInput, WebViewModifiers, WebViewOperationId, WebViewOperationResult, WebViewOptions,
    WebViewRequest, WebViewResponse, WebViewResponseResult, WebViewSurface, WebViewViewport,
};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, ContextMenuRequestedEventHandler,
    CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, CursorChangedEventHandler,
    GetCookiesCompletedHandler, MoveFocusRequestedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, ScriptDialogOpeningEventHandler,
};
use windows::Win32::Foundation::{HMODULE, POINT, RECT};
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LoadLibraryExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetIconInfo, HCURSOR, HICON, ICONINFO, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_NO,
    IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_UPARROW, IDC_WAIT,
    LoadCursorW,
};
use windows::core::{BOOL, HRESULT, IUnknown, Interface, PCSTR, PCWSTR, PWSTR};

use crate::assets::FrameworkAsset;
use crate::presenter::{ExternalVisualHost, ExternalVisualTarget, WeakExternalVisualHost};

type CreateEnvironment =
    unsafe extern "system" fn(*const u16, *const u16, *mut c_void, *mut c_void) -> HRESULT;
type AvailableVersion = unsafe extern "system" fn(*const u16, *mut PWSTR) -> HRESULT;

const LOADER_NAME: &str = "WebView2Loader.dll";
const LOADER_ENVIRONMENT: &str = "UI_WEBVIEW_WEBVIEW2_LOADER";
static LOADER_ASSET: FrameworkAsset = FrameworkAsset {
    provider: "webview2",
    version: "1.0.3650.58",
    name: LOADER_NAME,
    bytes: include_bytes!("../../assets/webview2/WebView2Loader-x64.dll"),
};

/// Loader locations and profile storage used by one WebView2 provider.
#[derive(Clone, Debug, Default)]
pub(crate) struct WebView2Options {
    pub loader: Option<PathBuf>,
    pub browser_executable_folder: Option<PathBuf>,
    pub user_data_folder: Option<PathBuf>,
}

struct Loader {
    _module: HMODULE,
    create_environment: CreateEnvironment,
    _available_version: AvailableVersion,
    _browser_version: String,
}

// LoadLibrary keeps the module alive forever, and WebView2's LOADER entry points are thread-safe.
unsafe impl Send for Loader {}
unsafe impl Sync for Loader {}

struct Apartment {
    uninitialize: bool,
}

impl Apartment {
    fn enter() -> Result<Self, WebViewError> {
        // WebView2 requires an initialized UI-thread apartment for its callbacks.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if initialized.is_err() {
            return Err(WebViewError::Unavailable(format!(
                "CoInitializeEx for WebView2: {initialized:?}"
            )));
        }
        Ok(Self { uninitialize: true })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.uninitialize {
            // SAFETY: this balances the successful CoInitializeEx in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

enum EnvironmentState {
    Loading,
    Ready(ICoreWebView2Environment),
    Failed(String),
}

struct RuntimeInner {
    _apartment: Apartment,
    loader: &'static Loader,
    options: WebView2Options,
    environment: RefCell<EnvironmentState>,
    waiting: RefCell<Vec<Weak<WebView2Browser>>>,
    views: RefCell<FastMap<WebViewId, Weak<WebView2Browser>>>,
    surfaces: Rc<RefCell<FastMap<u64, WeakExternalVisualHost>>>,
    next_view: Cell<u64>,
}

/// The process-scoped WebView2 service for one Win32 backend.
pub(crate) struct WebView2Runtime {
    inner: Rc<RuntimeInner>,
}

struct NativeState {
    controller: ICoreWebView2Controller,
    controller3: ICoreWebView2Controller3,
    composition: ICoreWebView2CompositionController,
    page: ICoreWebView2,
    target: ExternalVisualTarget,
    tokens: Vec<(CallbackKind, i64)>,
}

enum NativeRequest {
    ContextMenu {
        args: ICoreWebView2ContextMenuRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
        commands: FastMap<Id, i32>,
    },
    ScriptDialog {
        args: ICoreWebView2ScriptDialogOpeningEventArgs,
        deferral: ICoreWebView2Deferral,
    },
    Permission {
        args: ICoreWebView2PermissionRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
    },
}

#[derive(Clone, Copy)]
enum CallbackKind {
    AcceleratorKey,
    ContextMenu,
    Cursor,
    MoveFocus,
    NavigationStarting,
    NavigationCompleted,
    NewWindow,
    ScriptDialogOpening,
    PermissionRequested,
    ProcessFailed,
}

/// One visual-hosting WebView2 controller and its portable browser handle.
pub(crate) struct WebView2Browser {
    id: WebViewId,
    runtime: Weak<RuntimeInner>,
    visual_host: ExternalVisualHost,
    target: RefCell<Option<ExternalVisualTarget>>,
    native: RefCell<Option<NativeState>>,
    viewport: Cell<WebViewViewport>,
    visible: Cell<bool>,
    focused: Cell<bool>,
    closed: Cell<bool>,
    pending_url: RefCell<String>,
    current_url: RefCell<String>,
    pointer_x: Cell<f32>,
    pointer_y: Cell<f32>,
    pointer_inside: Cell<bool>,
    pressed_buttons: Cell<u8>,
    accelerator_chords: RefCell<FastSet<ui_core::input::shortcut::KeyChord>>,
    handled_accelerators: RefCell<FastSet<u16>>,
    context_menu_mode: Cell<WebViewContextMenuMode>,
    event_queue: RefCell<WebViewEventQueue>,
    requests: RefCell<PendingWebViewRequests>,
    native_requests: RefCell<FastMap<u64, NativeRequest>>,
    operations: RefCell<PendingWebViewOperations>,
    frame: RefCell<Option<WebViewFrame>>,
    waker: RefCell<Option<Waker>>,
}

impl WebView2Runtime {
    pub(crate) fn discover(
        surfaces: Rc<RefCell<FastMap<u64, WeakExternalVisualHost>>>,
    ) -> Result<Self, WebViewError> {
        Self::with_options(WebView2Options::default(), surfaces)
    }

    pub(crate) fn with_options(
        options: WebView2Options,
        surfaces: Rc<RefCell<FastMap<u64, WeakExternalVisualHost>>>,
    ) -> Result<Self, WebViewError> {
        let apartment = Apartment::enter()?;
        let loader = loader(options.loader.as_deref())?;
        let user_data_folder = options
            .user_data_folder
            .clone()
            .unwrap_or_else(default_user_data_folder);
        std::fs::create_dir_all(&user_data_folder).map_err(|error| {
            WebViewError::Unavailable(format!(
                "create WebView2 user data folder {}: {error}",
                user_data_folder.display()
            ))
        })?;
        let inner = Rc::new(RuntimeInner {
            _apartment: apartment,
            loader,
            options: WebView2Options {
                user_data_folder: Some(user_data_folder),
                ..options
            },
            environment: RefCell::new(EnvironmentState::Loading),
            waiting: RefCell::new(Vec::new()),
            views: RefCell::new(FastMap::default()),
            surfaces,
            next_view: Cell::new(1),
        });
        start_environment(&inner)?;
        Ok(Self { inner })
    }

    fn create_browser(&self, options: WebViewOptions) -> Result<Rc<dyn WebView>, WebViewError> {
        let viewport = options.viewport.validate()?;
        if options.surface.is_none() {
            return Err(WebViewError::Backend(String::from(
                "WebView2 visual hosting requires a host surface id",
            )));
        }
        let surface = options.surface.ok_or(WebViewError::InvalidSize)?;
        let visual_host = {
            let surfaces = self.inner.surfaces.borrow();
            surfaces
                .get(&surface.0)
                .and_then(WeakExternalVisualHost::upgrade)
                .ok_or_else(|| {
                    WebViewError::Backend(format!(
                        "no DirectComposition host for surface {}",
                        surface.0
                    ))
                })?
        };
        let target = visual_host.create_target().map_err(WebViewError::Backend)?;
        let id = WebViewId(self.inner.next_view.get());
        self.inner.next_view.set(id.0.checked_add(1).ok_or_else(|| {
            WebViewError::Backend(String::from("WebView2 view identity exhausted"))
        })?);
        let browser = Rc::new(WebView2Browser {
            id,
            runtime: Rc::downgrade(&self.inner),
            visual_host,
            target: RefCell::new(Some(target)),
            native: RefCell::new(None),
            viewport: Cell::new(viewport),
            visible: Cell::new(true),
            focused: Cell::new(false),
            closed: Cell::new(false),
            pending_url: RefCell::new(options.url.clone()),
            current_url: RefCell::new(options.url),
            pointer_x: Cell::new(0.0),
            pointer_y: Cell::new(0.0),
            pointer_inside: Cell::new(false),
            pressed_buttons: Cell::new(0),
            accelerator_chords: RefCell::new(FastSet::default()),
            handled_accelerators: RefCell::new(FastSet::default()),
            context_menu_mode: Cell::new(WebViewContextMenuMode::Native),
            event_queue: RefCell::new(WebViewEventQueue::new()),
            requests: RefCell::new(PendingWebViewRequests::new(id)),
            native_requests: RefCell::new(FastMap::default()),
            operations: RefCell::new(PendingWebViewOperations::new(id)),
            frame: RefCell::new(None),
            waker: RefCell::new(None),
        });
        self.inner
            .views
            .borrow_mut()
            .insert(id, Rc::downgrade(&browser));
        self.start_or_wait(&browser);
        Ok(browser)
    }

    fn start_or_wait(&self, browser: &Rc<WebView2Browser>) {
        match &*self.inner.environment.borrow() {
            EnvironmentState::Ready(environment) => browser.start(environment.clone()),
            EnvironmentState::Loading => {
                self.inner.waiting.borrow_mut().push(Rc::downgrade(browser))
            }
            EnvironmentState::Failed(reason) => browser.fail(reason.clone()),
        }
    }
}

impl WebViewHost for WebView2Runtime {
    fn capabilities(&self) -> WebViewCapabilities {
        WebViewCapabilities {
            carrier: WebViewCarrier::Visual,
            keyboard: Some(KeyboardCapabilities {
                delivery: KeyboardDelivery::NativeFocus,
                named_keys: false,
                committed_text: false,
            }),
            focus: Some(ui_webview::FocusCapabilities {
                reports_page_focus: false,
                engine_handoff: true,
                pointer_lock: false,
            }),
            ime: Some(ImeCapabilities {
                delivery: KeyboardDelivery::NativeFocus,
                preedit: false,
                delete_surrounding: false,
                surrounding_text: false,
                purpose_and_hints: false,
                caret_geometry: false,
            }),
            cursor: Some(ui_webview::CursorCapabilities {
                named_shapes: true,
                custom_images: true,
                hidden: true,
            }),
            // Native focus lets WebView2 service ordinary editing shortcuts directly. The
            // portable request/response clipboard HAL is not installed yet.
            clipboard: None,
            cookies: Some(CookieCapabilities {
                read: true,
                named_read: true,
                write: true,
                clear: true,
                clear_all: true,
                http_only: true,
            }),
            drag_drop: None,
            dialogs: Some(DialogCapabilities {
                javascript: true,
                file_chooser: false,
                permissions: true,
            }),
            accessibility: None,
        }
    }

    fn create(&self, options: WebViewOptions) -> Result<Rc<dyn WebView>, WebViewError> {
        self.create_browser(options)
    }

    fn pump(&self) {}

    fn next_deadline(&self) -> Option<Instant> {
        None
    }

    fn close_all(&self) {
        let views: Vec<Rc<WebView2Browser>> = self
            .inner
            .views
            .borrow()
            .values()
            .filter_map(Weak::upgrade)
            .collect();
        for view in views {
            view.close();
        }
        self.inner.waiting.borrow_mut().clear();
    }

    fn is_idle(&self) -> bool {
        self.inner
            .views
            .borrow()
            .values()
            .all(|view| view.upgrade().is_none_or(|view| view.closed.get()))
    }
}

impl WebView2Browser {
    fn start(self: &Rc<Self>, environment: ICoreWebView2Environment) {
        if self.closed.get() {
            return;
        }
        let environment3 = match environment.cast::<ICoreWebView2Environment3>() {
            Ok(environment3) => environment3,
            Err(error) => {
                self.fail(format!(
                    "WebView2 runtime has no composition-controller interface: {error}"
                ));
                return;
            }
        };
        let parent = self
            .visual_host
            .window()
            .ok_or_else(|| String::from("the DirectComposition host has no window"));
        let parent = match parent {
            Ok(parent) => parent,
            Err(error) => {
                self.fail(error);
                return;
            }
        };
        let browser = Rc::downgrade(self);
        let callback = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(
            move |status, controller| {
                let Some(browser) = browser.upgrade() else {
                    return Ok(());
                };
                if let Err(error) = status {
                    browser.fail(format!("WebView2 composition controller failed: {error}"));
                    return Ok(());
                }
                let Some(controller) = controller else {
                    browser.fail(String::from("WebView2 returned no composition controller"));
                    return Ok(());
                };
                browser.configure(controller);
                Ok(())
            },
        ));
        if let Err(error) =
            unsafe { environment3.CreateCoreWebView2CompositionController(parent, &callback) }
        {
            self.fail(format!(
                "create the WebView2 composition controller: {error}"
            ));
        }
    }

    fn configure(self: &Rc<Self>, composition: ICoreWebView2CompositionController) {
        let controller = match composition.cast::<ICoreWebView2Controller>() {
            Ok(controller) => controller,
            Err(error) => {
                self.fail(format!(
                    "WebView2 composition controller has no base controller: {error}"
                ));
                return;
            }
        };
        let controller3 = match controller.cast::<ICoreWebView2Controller3>() {
            Ok(controller3) => controller3,
            Err(error) => {
                if let Err(close_error) = unsafe { controller.Close() } {
                    log::warn!("close unusable WebView2 controller: {close_error}");
                }
                self.fail(format!("WebView2 controller has no DPI interface: {error}"));
                return;
            }
        };
        let page = match unsafe { controller.CoreWebView2() } {
            Ok(page) => page,
            Err(error) => {
                if let Err(close_error) = unsafe { controller.Close() } {
                    log::warn!("close WebView2 controller without a page: {close_error}");
                }
                self.fail(format!("get the WebView2 page: {error}"));
                return;
            }
        };
        let visual = self
            .target
            .borrow()
            .as_ref()
            .map(|target| target.visual().clone());
        let visual = match visual {
            Some(visual) => visual,
            None => {
                self.fail(String::from(
                    "the WebView2 visual target was dropped before controller creation",
                ));
                return;
            }
        };
        let visual = match visual.cast::<IUnknown>() {
            Ok(visual) => visual,
            Err(error) => {
                self.fail(format!("cast the WebView2 root visual: {error}"));
                return;
            }
        };
        if let Err(error) = unsafe { composition.SetRootVisualTarget(&visual) } {
            if let Err(close_error) = unsafe { controller.Close() } {
                log::warn!("close WebView2 controller after visual-target failure: {close_error}");
            }
            self.fail(format!("set the WebView2 root visual: {error}"));
            return;
        }
        let mut target = match self.target.borrow_mut().take() {
            Some(target) => target,
            None => {
                self.fail(String::from("the WebView2 visual target disappeared"));
                return;
            }
        };
        if let Err(error) = target.attach() {
            if let Err(root_error) = unsafe { composition.SetRootVisualTarget(None::<&IUnknown>) } {
                log::warn!("remove failed WebView2 root visual target: {root_error}");
            }
            if let Err(close_error) = unsafe { controller.Close() } {
                log::warn!("close WebView2 controller after attach failure: {close_error}");
            }
            self.fail(format!("attach the WebView2 visual: {error}"));
            return;
        }
        let mut tokens = Vec::new();
        if let Err(error) = self.install_events(&page, &controller, &composition, &mut tokens) {
            remove_events(&controller, &composition, &page, tokens.drain(..));
            if let Err(root_error) = unsafe { composition.SetRootVisualTarget(None::<&IUnknown>) } {
                log::warn!("remove failed WebView2 root visual target: {root_error}");
            }
            if let Err(close_error) = unsafe { controller.Close() } {
                log::warn!("close WebView2 controller after event setup failure: {close_error}");
            }
            self.fail(error);
            return;
        }
        *self.native.borrow_mut() = Some(NativeState {
            controller,
            controller3,
            composition,
            page,
            target,
            tokens,
        });
        if let Err(error) = self
            .apply_size()
            .and_then(|()| self.apply_visibility())
            .and_then(|()| self.apply_focus())
        {
            self.fail(error.to_string());
            return;
        }
        let url = self.pending_url.borrow().clone();
        if let Err(error) = self.navigate_now(&url) {
            self.fail(error.to_string());
            return;
        }
        self.publish_visual();
        self.push_event(WebViewEvent::Loading(true));
    }

    fn install_events(
        self: &Rc<Self>,
        page: &ICoreWebView2,
        controller: &ICoreWebView2Controller,
        composition: &ICoreWebView2CompositionController,
        tokens: &mut Vec<(CallbackKind, i64)>,
    ) -> Result<(), String> {
        let cursor_browser = Rc::downgrade(self);
        let cursor_handler = CursorChangedEventHandler::create(Box::new(move |_sender, _args| {
            if let Some(browser) = cursor_browser.upgrade() {
                browser.publish_cursor();
            }
            Ok(())
        }));
        let mut token = 0;
        unsafe { composition.add_CursorChanged(&cursor_handler, &mut token) }
            .map_err(|error| format!("listen for WebView2 cursors: {error}"))?;
        tokens.push((CallbackKind::Cursor, token));

        let focus_browser = Rc::downgrade(self);
        let focus_handler =
            MoveFocusRequestedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON::default();
                unsafe { args.Reason(&mut reason) }?;
                let next = reason != COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS;
                unsafe { args.SetHandled(true) }?;
                if let Some(browser) = focus_browser.upgrade() {
                    browser.push_event(WebViewEvent::FocusMoveRequested { next });
                }
                Ok(())
            }));
        let mut token = 0;
        unsafe { controller.add_MoveFocusRequested(&focus_handler, &mut token) }
            .map_err(|error| format!("listen for WebView2 focus moves: {error}"))?;
        tokens.push((CallbackKind::MoveFocus, token));

        let accelerator_browser = Rc::downgrade(self);
        let accelerator =
            AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut virtual_key = 0;
                unsafe {
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut virtual_key)?;
                }
                let handled = if let Some(browser) = accelerator_browser.upgrade() {
                    if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_UP
                        || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_UP
                    {
                        browser
                            .handled_accelerators
                            .borrow_mut()
                            .remove(&(virtual_key as u16))
                    } else if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        let held = crate::input::modifiers();
                        let matched =
                            crate::input::key(virtual_key as u16, held).is_some_and(|key| {
                                browser
                                    .accelerator_chords
                                    .borrow()
                                    .iter()
                                    .any(|chord| chord.matches(key, held))
                            });
                        if matched {
                            browser
                                .handled_accelerators
                                .borrow_mut()
                                .insert(virtual_key as u16);
                        }
                        matched
                    } else {
                        false
                    }
                } else {
                    false
                };
                unsafe { args.SetHandled(handled) }?;
                Ok(())
            }));
        let mut token = 0;
        unsafe { controller.add_AcceleratorKeyPressed(&accelerator, &mut token) }
            .map_err(|error| format!("listen for WebView2 accelerator keys: {error}"))?;
        tokens.push((CallbackKind::AcceleratorKey, token));

        let navigation_started_browser = Rc::downgrade(self);
        let navigation_started =
            NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut uri = PWSTR::null();
                unsafe { args.Uri(&mut uri) }?;
                let uri = take_pwstr(uri);
                if let Some(browser) = navigation_started_browser.upgrade() {
                    if !uri.is_empty() {
                        *browser.current_url.borrow_mut() = uri;
                    }
                    browser.push_event(WebViewEvent::Loading(true));
                }
                Ok(())
            }));
        let mut token = 0;
        unsafe { page.add_NavigationStarting(&navigation_started, &mut token) }
            .map_err(|error| format!("listen for WebView2 navigations: {error}"))?;
        tokens.push((CallbackKind::NavigationStarting, token));

        let navigation_completed_browser = Rc::downgrade(self);
        let navigation_completed =
            NavigationCompletedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut success = BOOL(0);
                unsafe { args.IsSuccess(&mut success) }?;
                if success.as_bool() {
                    if let Some(browser) = navigation_completed_browser.upgrade() {
                        browser.push_event(WebViewEvent::Loading(false));
                    }
                } else {
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    let _ = unsafe { args.WebErrorStatus(&mut status) };
                    if let Some(browser) = navigation_completed_browser.upgrade() {
                        browser.push_event(WebViewEvent::LoadFailed {
                            url: browser.current_url.borrow().clone(),
                            reason: format!("WebView2 navigation error {status:?}"),
                        });
                        browser.push_event(WebViewEvent::Loading(false));
                    }
                }
                Ok(())
            }));
        let mut token = 0;
        unsafe { page.add_NavigationCompleted(&navigation_completed, &mut token) }
            .map_err(|error| format!("listen for completed WebView2 navigations: {error}"))?;
        tokens.push((CallbackKind::NavigationCompleted, token));

        let popup_browser = Rc::downgrade(self);
        let popup = NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut uri = PWSTR::null();
            unsafe { args.Uri(&mut uri) }?;
            let mut user_gesture = BOOL(0);
            let _ = unsafe { args.IsUserInitiated(&mut user_gesture) };
            let target_frame_name = args
                .cast::<ICoreWebView2NewWindowRequestedEventArgs2>()
                .ok()
                .and_then(|args| {
                    let mut name = PWSTR::null();
                    unsafe { args.Name(&mut name) }.ok()?;
                    Some(take_pwstr(name))
                })
                .unwrap_or_default();
            let popup_features = unsafe { args.WindowFeatures() }
                .ok()
                .is_some_and(|features| {
                    let mut has_position = BOOL(0);
                    let mut has_size = BOOL(0);
                    (unsafe { features.HasPosition(&mut has_position) }.is_ok()
                        && has_position.as_bool())
                        || (unsafe { features.HasSize(&mut has_size) }.is_ok()
                            && has_size.as_bool())
                });
            unsafe { args.SetHandled(true) }?;
            if let Some(browser) = popup_browser.upgrade() {
                browser.push_event(WebViewEvent::PopupRequested(PopupRequest {
                    url: take_pwstr(uri),
                    target_frame_name,
                    disposition: if popup_features {
                        PopupDisposition::NewPopup
                    } else {
                        PopupDisposition::NewWindow
                    },
                    user_gesture: user_gesture.as_bool(),
                }));
            }
            Ok(())
        }));
        let mut token = 0;
        unsafe { page.add_NewWindowRequested(&popup, &mut token) }
            .map_err(|error| format!("listen for WebView2 popups: {error}"))?;
        tokens.push((CallbackKind::NewWindow, token));

        let script_dialog_browser = Rc::downgrade(self);
        let script_dialog =
            ScriptDialogOpeningEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let deferral = unsafe { args.GetDeferral()? };
                let mut uri = PWSTR::null();
                let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
                let mut message = PWSTR::null();
                let mut default_text = PWSTR::null();
                unsafe {
                    args.Uri(&mut uri)?;
                    args.Kind(&mut kind)?;
                    args.Message(&mut message)?;
                    args.DefaultText(&mut default_text)?;
                }
                let kind = if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM {
                    JavascriptDialogKind::Confirm
                } else if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT {
                    JavascriptDialogKind::Prompt
                } else if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD {
                    JavascriptDialogKind::BeforeUnload
                } else {
                    JavascriptDialogKind::Alert
                };
                let request =
                    WebViewRequest::Dialog(DialogRequest::Javascript(JavascriptDialogRequest {
                        kind,
                        message: take_pwstr(message),
                        default_prompt: take_pwstr(default_text),
                        origin_url: take_pwstr(uri),
                    }));
                let native = NativeRequest::ScriptDialog { args, deferral };
                if let Some(browser) = script_dialog_browser.upgrade() {
                    browser.request(request, native);
                } else if let Err(error) = deny_native_request(native) {
                    log::warn!("cancel orphaned WebView2 script dialog: {error}");
                }
                Ok(())
            }));
        let mut token = 0;
        unsafe { page.add_ScriptDialogOpening(&script_dialog, &mut token) }
            .map_err(|error| format!("listen for WebView2 script dialogs: {error}"))?;
        tokens.push((CallbackKind::ScriptDialogOpening, token));

        let permission_browser = Rc::downgrade(self);
        let permission = PermissionRequestedEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let deferral = unsafe { args.GetDeferral()? };
            let mut uri = PWSTR::null();
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            unsafe {
                args.Uri(&mut uri)?;
                args.PermissionKind(&mut kind)?;
            }
            let request = WebViewRequest::Dialog(DialogRequest::Permission(PermissionRequest {
                origin_url: take_pwstr(uri),
                permissions: vec![permission_name(kind).into()],
            }));
            let native = NativeRequest::Permission { args, deferral };
            if let Some(browser) = permission_browser.upgrade() {
                browser.request(request, native);
            } else if let Err(error) = deny_native_request(native) {
                log::warn!("cancel orphaned WebView2 permission: {error}");
            }
            Ok(())
        }));
        let mut token = 0;
        unsafe { page.add_PermissionRequested(&permission, &mut token) }
            .map_err(|error| format!("listen for WebView2 permissions: {error}"))?;
        tokens.push((CallbackKind::PermissionRequested, token));

        let context_menu_browser = Rc::downgrade(self);
        let context_menu =
            ContextMenuRequestedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let Some(browser) = context_menu_browser.upgrade() else {
                    return Ok(());
                };
                if browser.closed.get()
                    || browser.context_menu_mode.get() == WebViewContextMenuMode::Native
                {
                    return Ok(());
                }
                let (items, commands) = read_webview2_context_menu(&args)?;
                if items.is_empty() {
                    // An empty host menu has nothing it could render or select.
                    return Ok(());
                }
                let mut location = POINT::default();
                unsafe { args.Location(&mut location)? };
                let scale = browser.viewport.get().scale;
                let request = WebViewRequest::ContextMenu(ContextMenuRequest {
                    view: browser.id,
                    position: Point::new(location.x as f32 / scale, location.y as f32 / scale),
                    items,
                });
                unsafe { args.SetHandled(true)? };
                let deferral = unsafe { args.GetDeferral()? };
                browser.request(
                    request,
                    NativeRequest::ContextMenu {
                        args,
                        deferral,
                        commands,
                    },
                );
                Ok(())
            }));
        let context_page = page
            .cast::<ICoreWebView2_11>()
            .map_err(|error| format!("WebView2 runtime has no context-menu interface: {error}"))?;
        let mut token = 0;
        unsafe { context_page.add_ContextMenuRequested(&context_menu, &mut token) }
            .map_err(|error| format!("listen for WebView2 context menus: {error}"))?;
        tokens.push((CallbackKind::ContextMenu, token));

        let failure_browser = Rc::downgrade(self);
        let failure = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            if let Some(args) = args {
                let _ = unsafe { args.ProcessFailedKind(&mut kind) };
            }
            if let Some(browser) = failure_browser.upgrade() {
                browser.fail(format!("WebView2 renderer process failed ({kind:?})"));
            }
            Ok(())
        }));
        let mut token = 0;
        unsafe { page.add_ProcessFailed(&failure, &mut token) }
            .map_err(|error| format!("listen for WebView2 process failures: {error}"))?;
        tokens.push((CallbackKind::ProcessFailed, token));
        Ok(())
    }

    fn publish_cursor(&self) {
        let native_binding = self.native.borrow();
        let Some(native) = native_binding.as_ref() else {
            return;
        };
        let mut cursor = HCURSOR::default();
        if unsafe { native.composition.Cursor(&mut cursor) }.is_err() {
            return;
        }
        let cursor = self.webview_cursor(cursor);
        self.push_event(WebViewEvent::PageCursorChanged { cursor });
    }

    fn webview_cursor(&self, cursor: HCURSOR) -> WebViewCursor {
        if cursor.is_invalid() {
            return WebViewCursor::Hidden;
        }
        if let Some(shape) = cursor_shape(cursor) {
            return WebViewCursor::Shape(shape);
        }
        let Some((hotspot_x, hotspot_y)) = cursor_hotspot(cursor) else {
            return WebViewCursor::Shape(CursorShape::Arrow);
        };
        let Some(image) = (unsafe { crate::shell::icon_picture(HICON(cursor.0)) }) else {
            return WebViewCursor::Shape(CursorShape::Arrow);
        };
        let cursor = WebViewCursor::Custom(WebViewCursorImage {
            width: image.width,
            height: image.height,
            hotspot_x,
            hotspot_y,
            scale: self.viewport.get().scale,
            rgba: std::sync::Arc::new(image.rgba),
        });
        if cursor.validate().is_ok() {
            cursor
        } else {
            WebViewCursor::Shape(CursorShape::Arrow)
        }
    }

    fn publish_visual(&self) {
        let Some(target) = self
            .native
            .borrow()
            .as_ref()
            .map(|native| native.target.id())
        else {
            return;
        };
        *self.frame.borrow_mut() = Some(WebViewFrame::Visual(Rc::new(VisualSurface { target })));
        self.wake();
    }

    fn apply_size(&self) -> Result<(), WebViewError> {
        let native_binding = self.native.borrow();
        let Some(native) = native_binding.as_ref() else {
            return Ok(());
        };
        let viewport = self.viewport.get();
        let right = viewport.x + viewport.width as f32;
        let bottom = viewport.y + viewport.height as f32;
        let bounds = RECT {
            left: scaled_signed(viewport.x, viewport.scale),
            top: scaled_signed(viewport.y, viewport.scale),
            right: scaled_signed(right, viewport.scale),
            bottom: scaled_signed(bottom, viewport.scale),
        };
        unsafe {
            native
                .controller3
                .SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)
        }
        .map_err(|error| WebViewError::Backend(format!("WebView2 SetBoundsMode: {error}")))?;
        unsafe {
            native
                .controller3
                .SetRasterizationScale(f64::from(viewport.scale))
        }
        .map_err(|error| {
            WebViewError::Backend(format!("WebView2 SetRasterizationScale: {error}"))
        })?;
        unsafe { native.controller.SetBounds(bounds) }
            .map_err(|error| WebViewError::Backend(format!("WebView2 SetBounds: {error}")))
    }

    fn apply_visibility(&self) -> Result<(), WebViewError> {
        let native_binding = self.native.borrow();
        let Some(native) = native_binding.as_ref() else {
            return Ok(());
        };
        unsafe { native.controller.SetIsVisible(self.visible.get()) }
            .map_err(|error| WebViewError::Backend(format!("WebView2 SetIsVisible: {error}")))
    }

    fn apply_focus(&self) -> Result<(), WebViewError> {
        if !self.focused.get() {
            // WebView2 has no "move focus out" operation. The host moves native focus to the
            // adjacent control, which delivers the controller's ordinary focus-loss path.
            return Ok(());
        }
        let native_binding = self.native.borrow();
        let Some(native) = native_binding.as_ref() else {
            return Ok(());
        };
        unsafe {
            native
                .controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
        }
        .map_err(|error| WebViewError::Backend(format!("WebView2 MoveFocus: {error}")))
    }

    fn navigate_now(&self, url: &str) -> Result<(), WebViewError> {
        let native = self.native.borrow();
        let native = native
            .as_ref()
            .ok_or(WebViewError::Unavailable(String::from(
                "WebView2 controller is still loading",
            )))?;
        if has_uri_scheme(url) {
            let uri = wide(url);
            unsafe { native.page.Navigate(PCWSTR::from_raw(uri.as_ptr())) }
                .map_err(|error| WebViewError::Backend(format!("WebView2 Navigate: {error}")))
        } else {
            let html = wide(url);
            unsafe {
                native
                    .page
                    .NavigateToString(PCWSTR::from_raw(html.as_ptr()))
            }
            .map_err(|error| WebViewError::Backend(format!("WebView2 NavigateToString: {error}")))
        }
    }

    fn send_mouse(
        &self,
        kind: COREWEBVIEW2_MOUSE_EVENT_KIND,
        key_state: COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
        mouse_data: u32,
        x: f32,
        y: f32,
    ) -> Result<(), WebViewError> {
        let native = self.native.borrow();
        let native = native.as_ref().ok_or(WebViewError::Closed)?;
        let scale = self.viewport.get().scale;
        let point = POINT {
            x: scaled_signed(x, scale),
            y: scaled_signed(y, scale),
        };
        unsafe {
            native
                .composition
                .SendMouseInput(kind, key_state, mouse_data, point)
        }
        .map_err(|error| WebViewError::Backend(format!("WebView2 SendMouseInput: {error}")))
    }

    fn send_scroll(
        &self,
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        modifiers: WebViewModifiers,
    ) -> Result<(), WebViewError> {
        let keys = mouse_modifiers(modifiers);
        if delta_x != 0.0 {
            self.send_mouse(
                COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL,
                keys,
                wheel_data(delta_x),
                x,
                y,
            )?;
        }
        if delta_y != 0.0 {
            self.send_mouse(
                COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL,
                keys,
                wheel_data(delta_y),
                x,
                y,
            )?;
        }
        Ok(())
    }

    fn cancel_pointer(&self) -> Result<(), WebViewError> {
        let was_inside = self.pointer_inside.get();
        let buttons = self.pressed_buttons.replace(0);
        if !was_inside && buttons == 0 {
            return Ok(());
        }
        let x = self.pointer_x.get();
        let y = self.pointer_y.get();
        let mut first_error = None;
        for (bit, button) in [
            (1, WebViewButton::Left),
            (2, WebViewButton::Middle),
            (4, WebViewButton::Right),
        ] {
            if buttons & bit == 0 {
                continue;
            }
            if let Err(error) = self.send_mouse(
                mouse_button_kind(button, false, 1),
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                0,
                x,
                y,
            ) {
                if first_error.is_some() {
                    log::warn!("cancel WebView2 pointer button: {error}");
                } else {
                    first_error = Some(error);
                }
            }
        }
        if was_inside {
            if let Err(error) = self.send_mouse(
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                0,
                x,
                y,
            ) {
                if first_error.is_some() {
                    log::warn!("cancel WebView2 pointer: {error}");
                } else {
                    first_error = Some(error);
                }
            }
        }
        self.pointer_inside.set(false);
        first_error.map_or(Ok(()), Err)
    }

    fn cookie_manager(&self) -> Result<ICoreWebView2CookieManager, WebViewError> {
        let page = self
            .native
            .borrow()
            .as_ref()
            .map(|native| native.page.clone())
            .ok_or_else(|| {
                WebViewError::Unavailable("WebView2 is not ready for cookie access".into())
            })?;
        let page = page.cast::<ICoreWebView2_2>().map_err(|error| {
            WebViewError::Unavailable(format!(
                "WebView2 runtime has no cookie-manager interface: {error}"
            ))
        })?;
        unsafe { page.CookieManager() }
            .map_err(|error| WebViewError::Backend(format!("WebView2 CookieManager: {error}")))
    }

    fn request(&self, body: WebViewRequest, native: NativeRequest) {
        if self.closed.get() {
            if let Err(error) = deny_native_request(native) {
                log::warn!("cancel closed WebView2 request: {error}");
            }
            return;
        }
        if let Err(error) = self.event_queue.borrow().can_accept() {
            if let Err(cancel_error) = deny_native_request(native) {
                log::warn!("cancel rejected WebView2 request: {cancel_error}");
            }
            self.event_queue.borrow_mut().fail(error);
            self.wake();
            return;
        }
        let request = match self.requests.borrow_mut().issue(body.clone()) {
            Ok(request) => request,
            Err(error) => {
                if let Err(cancel_error) = deny_native_request(native) {
                    log::warn!("cancel unavailable WebView2 request: {cancel_error}");
                }
                self.event_queue.borrow_mut().fail(error);
                self.wake();
                return;
            }
        };
        self.native_requests
            .borrow_mut()
            .insert(request.serial, native);
        self.push_event(WebViewEvent::Requested { request, body });
    }

    fn cancel_requests(&self) {
        let native_requests = std::mem::take(&mut *self.native_requests.borrow_mut());
        for (_, native) in native_requests {
            if let Err(error) = deny_native_request(native) {
                log::warn!("cancel WebView2 request: {error}");
            }
        }
        let _ = self.requests.borrow_mut().cancel_all();
    }

    fn begin_operation(&self) -> Result<WebViewOperationId, WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        self.operations.borrow_mut().issue()
    }

    fn reject_operation(&self, operation: WebViewOperationId) {
        if let Err(error) = self.operations.borrow_mut().complete(operation) {
            log::warn!("discard failed WebView2 operation: {error}");
        }
    }

    fn complete_operation(
        &self,
        operation: WebViewOperationId,
        result: Result<WebViewOperationResult, WebViewError>,
    ) {
        if let Err(error) = self.operations.borrow_mut().complete(operation) {
            log::warn!("ignore stale WebView2 operation completion: {error}");
            return;
        }
        self.push_event(WebViewEvent::OperationCompleted { operation, result });
    }

    fn fail_operations(&self, error: WebViewError) {
        let operations = self.operations.borrow_mut().cancel_all();
        for operation in operations {
            let event = WebViewEvent::OperationCompleted {
                operation,
                result: Err(error.clone()),
            };
            if let Err(queue_error) = self.event_queue.borrow_mut().push(event) {
                log::warn!("queue WebView2 operation cancellation: {queue_error}");
            }
        }
    }

    fn push_event(&self, event: WebViewEvent) {
        let mut queue = self.event_queue.borrow_mut();
        if let Err(error) = queue.push(event) {
            queue.fail(error);
        }
        drop(queue);
        self.wake();
    }

    fn fail(&self, reason: String) {
        self.fail_operations(WebViewError::Backend(reason.clone()));
        self.cancel_requests();
        self.handled_accelerators.borrow_mut().clear();
        self.close_native();
        self.target.borrow_mut().take();
        self.frame.borrow_mut().take();
        self.event_queue
            .borrow_mut()
            .fail(WebViewError::Backend(reason));
        self.closed.set(true);
        self.wake();
    }

    fn wake(&self) {
        if let Some(waker) = self.waker.borrow_mut().take() {
            waker.wake();
        }
    }

    fn close_native(&self) {
        let Some(mut native) = self.native.borrow_mut().take() else {
            return;
        };
        remove_events(
            &native.controller,
            &native.composition,
            &native.page,
            native.tokens.drain(..),
        );
        if let Err(error) = unsafe { native.composition.SetRootVisualTarget(None::<&IUnknown>) } {
            log::warn!("remove WebView2 root visual target: {error}");
        }
        if let Err(error) = unsafe { native.controller.Close() } {
            log::warn!("close WebView2 controller: {error}");
        }
    }
}

fn remove_events(
    controller: &ICoreWebView2Controller,
    composition: &ICoreWebView2CompositionController,
    page: &ICoreWebView2,
    tokens: impl IntoIterator<Item = (CallbackKind, i64)>,
) {
    for (kind, token) in tokens {
        let result = unsafe {
            match kind {
                CallbackKind::AcceleratorKey => controller.remove_AcceleratorKeyPressed(token),
                CallbackKind::ContextMenu => page
                    .cast::<ICoreWebView2_11>()
                    .and_then(|page| page.remove_ContextMenuRequested(token)),
                CallbackKind::Cursor => composition.remove_CursorChanged(token),
                CallbackKind::MoveFocus => controller.remove_MoveFocusRequested(token),
                CallbackKind::NavigationStarting => page.remove_NavigationStarting(token),
                CallbackKind::NavigationCompleted => page.remove_NavigationCompleted(token),
                CallbackKind::NewWindow => page.remove_NewWindowRequested(token),
                CallbackKind::ScriptDialogOpening => page.remove_ScriptDialogOpening(token),
                CallbackKind::PermissionRequested => page.remove_PermissionRequested(token),
                CallbackKind::ProcessFailed => page.remove_ProcessFailed(token),
            }
        };
        if let Err(error) = result {
            log::warn!("remove WebView2 callback: {error}");
        }
    }
}

fn deny_native_request(native: NativeRequest) -> Result<(), WebViewError> {
    match native {
        NativeRequest::ContextMenu { args, deferral, .. } => {
            let handled = unsafe { args.SetHandled(true) }.map_err(|error| {
                WebViewError::Backend(format!("suppress WebView2 context menu: {error}"))
            });
            let completed = unsafe { deferral.Complete() }.map_err(|error| {
                WebViewError::Backend(format!("complete WebView2 context menu deferral: {error}"))
            });
            handled.and(completed)
        }
        NativeRequest::ScriptDialog { deferral, .. } => unsafe { deferral.Complete() }
            .map_err(|error| WebViewError::Backend(format!("cancel WebView2 dialog: {error}"))),
        NativeRequest::Permission { args, deferral } => {
            let state = unsafe {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)
                    .map_err(|error| {
                        WebViewError::Backend(format!("deny WebView2 permission: {error}"))
                    })
            };
            let completed = unsafe { deferral.Complete() }.map_err(|error| {
                WebViewError::Backend(format!("complete WebView2 permission deferral: {error}"))
            });
            state.and(completed)
        }
    }
}

fn complete_native_request(
    native: NativeRequest,
    result: &WebViewResponseResult,
) -> Result<(), WebViewError> {
    match (native, result) {
        (
            NativeRequest::ContextMenu {
                args,
                deferral,
                commands,
            },
            WebViewResponseResult::ContextMenu(selected),
        ) => {
            let selected = selected
                .map(|id| commands.get(&id).copied().ok_or(WebViewError::Unsupported))
                .transpose()?;
            let handled = unsafe { args.SetHandled(true) }.map_err(|error| {
                WebViewError::Backend(format!("apply WebView2 context menu: {error}"))
            });
            let selected = selected.map_or(Ok(()), |command| {
                unsafe { args.SetSelectedCommandId(command) }.map_err(|error| {
                    WebViewError::Backend(format!("select WebView2 context-menu command: {error}"))
                })
            });
            let completed = unsafe { deferral.Complete() }.map_err(|error| {
                WebViewError::Backend(format!("complete WebView2 context menu deferral: {error}"))
            });
            handled.and(selected).and(completed)
        }
        (
            NativeRequest::ScriptDialog { args, deferral },
            WebViewResponseResult::JavascriptDialog(response),
        ) => {
            let action = unsafe {
                match response {
                    JavascriptDialogResponse::Accept => args.Accept(),
                    JavascriptDialogResponse::Cancel => Ok(()),
                    JavascriptDialogResponse::Prompt(text) => {
                        let text = wide_text(text);
                        args.SetResultText(PCWSTR(text.as_ptr()))
                            .and_then(|()| args.Accept())
                    }
                    _ => return Err(WebViewError::Unsupported),
                }
            }
            .map_err(|error| {
                WebViewError::Backend(format!("complete WebView2 script dialog: {error}"))
            });
            let completed = unsafe { deferral.Complete() }.map_err(|error| {
                WebViewError::Backend(format!("complete WebView2 dialog deferral: {error}"))
            });
            action.and(completed)
        }
        (
            NativeRequest::Permission { args, deferral },
            WebViewResponseResult::Permission(accepted),
        ) => {
            let state = if *accepted {
                COREWEBVIEW2_PERMISSION_STATE_ALLOW
            } else {
                COREWEBVIEW2_PERMISSION_STATE_DENY
            };
            let action = unsafe { args.SetState(state) }.map_err(|error| {
                WebViewError::Backend(format!("resolve WebView2 permission: {error}"))
            });
            let completed = unsafe { deferral.Complete() }.map_err(|error| {
                WebViewError::Backend(format!("complete WebView2 permission deferral: {error}"))
            });
            action.and(completed)
        }
        _ => Err(WebViewError::Unsupported),
    }
}

const MAX_CONTEXT_MENU_ITEMS: usize = 256;

fn read_webview2_context_menu(
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
) -> windows::core::Result<(Vec<MenuItem>, FastMap<Id, i32>)> {
    let collection = unsafe { args.MenuItems()? };
    let mut items = Vec::new();
    let mut commands = FastMap::default();
    let mut next_id = 1;
    let mut remaining = MAX_CONTEXT_MENU_ITEMS;
    read_webview2_context_menu_items(
        &collection,
        &mut items,
        &mut commands,
        &mut next_id,
        &mut remaining,
    )?;
    Ok((items, commands))
}

fn read_webview2_context_menu_items(
    collection: &ICoreWebView2ContextMenuItemCollection,
    items: &mut Vec<MenuItem>,
    commands: &mut FastMap<Id, i32>,
    next_id: &mut u64,
    remaining: &mut usize,
) -> windows::core::Result<()> {
    let mut count = 0;
    unsafe { collection.Count(&mut count)? };
    for index in 0..count {
        if *remaining == 0 {
            break;
        }
        *remaining -= 1;
        let native = unsafe { collection.GetValueAtIndex(index)? };
        let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
        unsafe { native.Kind(&mut kind)? };
        if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR {
            items.push(MenuItem::separator());
            continue;
        }
        let mut label = PWSTR::null();
        let mut shortcut = PWSTR::null();
        unsafe {
            native.Label(&mut label)?;
            native.ShortcutKeyDescription(&mut shortcut)?;
        }
        let label = take_pwstr(label);
        let shortcut = take_pwstr(shortcut);
        let mut enabled = BOOL(0);
        let mut checked = BOOL(0);
        unsafe {
            native.IsEnabled(&mut enabled)?;
            native.IsChecked(&mut checked)?;
        }
        let id = Id::from_u64(*next_id);
        *next_id = next_id.wrapping_add(1).max(1);
        let mut item = if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU {
            let children = unsafe { native.Children()? };
            let mut children_items = Vec::new();
            read_webview2_context_menu_items(
                &children,
                &mut children_items,
                commands,
                next_id,
                remaining,
            )?;
            MenuItem::submenu(id, label, children_items)
        } else {
            let mut command = -1;
            unsafe { native.CommandId(&mut command)? };
            let mut item = MenuItem::new(id, label);
            item.enabled = command >= 0;
            if command >= 0 {
                commands.insert(id, command);
            }
            item
        };
        item.enabled &= enabled.as_bool();
        item.checked = checked.as_bool();
        if !shortcut.is_empty() {
            item = item.with_shortcut(shortcut);
        }
        items.push(item);
    }
    Ok(())
}

fn permission_name(kind: COREWEBVIEW2_PERMISSION_KIND) -> &'static str {
    if kind == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY {
        "autoplay"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA {
        "camera"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ {
        "clipboard-read"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE {
        "file-read-write"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION {
        "geolocation"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS {
        "local-fonts"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
        "microphone"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES {
        "midi-system-exclusive"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS {
        "multiple-automatic-downloads"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS {
        "notifications"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS {
        "sensors"
    } else if kind == COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT {
        "window-management"
    } else {
        "unknown"
    }
}

fn has_uri_scheme(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once(':') else {
        return false;
    };
    let mut characters = scheme.bytes();
    let Some(first) = characters.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, b'+' | b'-' | b'.')
        })
}

impl WebView for WebView2Browser {
    fn id(&self) -> WebViewId {
        self.id
    }

    fn capabilities(&self) -> WebViewCapabilities {
        self.runtime.upgrade().map_or(
            WebViewCapabilities {
                carrier: WebViewCarrier::Visual,
                keyboard: None,
                focus: None,
                ime: None,
                cursor: None,
                clipboard: None,
                cookies: Some(CookieCapabilities {
                    read: true,
                    named_read: true,
                    write: true,
                    clear: true,
                    clear_all: true,
                    http_only: true,
                }),
                drag_drop: None,
                dialogs: Some(DialogCapabilities {
                    javascript: true,
                    file_chooser: false,
                    permissions: true,
                }),
                accessibility: None,
            },
            |runtime| WebView2Runtime { inner: runtime }.capabilities(),
        )
    }

    fn navigate(&self, url: &str) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        *self.pending_url.borrow_mut() = url.to_owned();
        *self.current_url.borrow_mut() = url.to_owned();
        if self.native.borrow().is_some() {
            self.navigate_now(url)
        } else {
            Ok(())
        }
    }

    fn read_cookies(&self, url: &str) -> Result<WebViewOperationId, WebViewError> {
        self.read_cookies_matching(CookieFilter {
            url: url.into(),
            name: None,
        })
    }

    fn read_cookies_matching(
        &self,
        filter: CookieFilter,
    ) -> Result<WebViewOperationId, WebViewError> {
        filter.validate()?;
        let manager = self.cookie_manager()?;
        let operation = self.begin_operation()?;
        let runtime = self.runtime.clone();
        let id = self.id;
        let cookie_name = filter.name;
        let callback = GetCookiesCompletedHandler::create(Box::new(move |status, cookies| {
            let Some(browser) = runtime
                .upgrade()
                .and_then(|runtime| runtime.views.borrow().get(&id).and_then(Weak::upgrade))
            else {
                return Ok(());
            };
            let result = match (status, cookies) {
                (Err(error), _) => Err(WebViewError::Backend(format!(
                    "WebView2 GetCookies: {error}"
                ))),
                (Ok(()), Some(cookies)) => webview2_cookies(&cookies).map(|cookies| {
                    WebViewOperationResult::Cookies(
                        cookies
                            .into_iter()
                            .filter(|cookie| {
                                cookie_name.as_ref().is_none_or(|name| cookie.name == *name)
                            })
                            .collect(),
                    )
                }),
                (Ok(()), None) => Ok(WebViewOperationResult::Cookies(Vec::new())),
            };
            browser.complete_operation(operation, result);
            Ok(())
        }));
        let uri = wide_text(&filter.url);
        if let Err(error) = unsafe { manager.GetCookies(PCWSTR(uri.as_ptr()), &callback) } {
            self.reject_operation(operation);
            return Err(WebViewError::Backend(format!(
                "WebView2 could not read cookies: {error}"
            )));
        }
        Ok(operation)
    }

    fn set_cookie(&self, request: CookieSetRequest) -> Result<WebViewOperationId, WebViewError> {
        request.validate()?;
        let manager = self.cookie_manager()?;
        let (url_domain, url_path) = cookie_scope_from_url(&request.url)?;
        let domain = request
            .cookie
            .domain
            .as_deref()
            .unwrap_or(url_domain.as_str());
        let path = request.cookie.path.as_deref().unwrap_or(url_path.as_str());
        let name = wide_text(&request.cookie.name);
        let value = wide_text(&request.cookie.value);
        let domain = wide_text(domain);
        let path = wide_text(path);
        let cookie = unsafe {
            manager
                .CreateCookie(
                    PCWSTR(name.as_ptr()),
                    PCWSTR(value.as_ptr()),
                    PCWSTR(domain.as_ptr()),
                    PCWSTR(path.as_ptr()),
                )
                .map_err(|error| WebViewError::Backend(format!("WebView2 CreateCookie: {error}")))?
        };
        if let Some(expires) = request.cookie.expires {
            let expires = system_time_to_webview2_expires(expires)?;
            unsafe { cookie.SetExpires(expires) }.map_err(|error| {
                WebViewError::Backend(format!("WebView2 cookie expiry: {error}"))
            })?;
        }
        unsafe {
            cookie
                .SetIsHttpOnly(request.cookie.http_only)
                .and_then(|()| cookie.SetIsSecure(request.cookie.secure))
        }
        .map_err(|error| WebViewError::Backend(format!("WebView2 cookie flags: {error}")))?;
        if let Some(same_site) = request.cookie.same_site {
            let same_site = match same_site {
                CookieSameSite::NoRestriction => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE,
                CookieSameSite::Lax => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX,
                CookieSameSite::Strict => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
            };
            unsafe { cookie.SetSameSite(same_site) }.map_err(|error| {
                WebViewError::Backend(format!("WebView2 cookie SameSite: {error}"))
            })?;
        }
        let operation = self.begin_operation()?;
        if let Err(error) = unsafe { manager.AddOrUpdateCookie(&cookie) } {
            self.reject_operation(operation);
            return Err(WebViewError::Backend(format!(
                "WebView2 could not write the cookie: {error}"
            )));
        }
        self.complete_operation(operation, Ok(WebViewOperationResult::CookieSet));
        Ok(operation)
    }

    fn clear_cookies(
        &self,
        filter: Option<CookieFilter>,
    ) -> Result<WebViewOperationId, WebViewError> {
        if let Some(filter) = filter.as_ref() {
            filter.validate()?;
        }
        let manager = self.cookie_manager()?;
        let operation = self.begin_operation()?;
        let result = match filter {
            None => unsafe { manager.DeleteAllCookies() }.map_err(|error| {
                WebViewError::Backend(format!("WebView2 DeleteAllCookies: {error}"))
            }),
            Some(filter) => {
                let name = wide_text(filter.name.as_deref().unwrap_or_default());
                let uri = wide_text(&filter.url);
                unsafe { manager.DeleteCookies(PCWSTR(name.as_ptr()), PCWSTR(uri.as_ptr())) }
                    .map_err(|error| {
                        WebViewError::Backend(format!("WebView2 DeleteCookies: {error}"))
                    })
            }
        };
        if let Err(error) = result {
            self.reject_operation(operation);
            return Err(error);
        }
        self.complete_operation(operation, Ok(WebViewOperationResult::CookiesCleared));
        Ok(operation)
    }

    fn resize(&self, viewport: WebViewViewport) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        self.viewport.set(viewport.validate()?);
        self.apply_size()
    }

    fn set_visible(&self, visible: bool) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        self.visible.set(visible);
        if !visible {
            self.handled_accelerators.borrow_mut().clear();
            self.cancel_pointer()?;
        }
        self.apply_visibility()
    }

    fn set_focus(&self, focused: bool) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        self.focused.set(focused);
        if !focused {
            self.handled_accelerators.borrow_mut().clear();
            self.cancel_pointer()?;
        }
        self.apply_focus()
    }

    fn input(&self, input: WebViewInput) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        match input {
            WebViewInput::PointerCancelled => self.cancel_pointer(),
            WebViewInput::PointerMove {
                x,
                y,
                leave,
                modifiers,
            } => {
                if leave {
                    self.pointer_inside.set(false);
                    self.send_mouse(
                        COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
                        mouse_modifiers(modifiers),
                        0,
                        0.0,
                        0.0,
                    )
                } else {
                    self.pointer_x.set(x);
                    self.pointer_y.set(y);
                    self.pointer_inside.set(true);
                    self.send_mouse(
                        COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE,
                        mouse_modifiers(modifiers),
                        0,
                        x,
                        y,
                    )
                }
            }
            WebViewInput::PointerMotion { .. } => Err(WebViewError::Unsupported),
            WebViewInput::PointerButton {
                x,
                y,
                button,
                pressed,
                clicks,
                modifiers,
            } => {
                let kind = mouse_button_kind(button, pressed, clicks);
                let result = self.send_mouse(kind, mouse_modifiers(modifiers), 0, x, y);
                if result.is_ok() {
                    self.pointer_x.set(x);
                    self.pointer_y.set(y);
                    self.pointer_inside.set(true);
                    let bit = match button {
                        WebViewButton::Left => 1,
                        WebViewButton::Middle => 2,
                        WebViewButton::Right => 4,
                    };
                    let buttons = self.pressed_buttons.get();
                    self.pressed_buttons.set(if pressed {
                        buttons | bit
                    } else {
                        buttons & !bit
                    });
                }
                result
            }
            WebViewInput::Scroll {
                x,
                y,
                delta_x,
                delta_y,
                modifiers,
                ..
            } => self.send_scroll(x, y, delta_x, delta_y, modifiers),
            WebViewInput::Key { .. }
            | WebViewInput::Text(_)
            | WebViewInput::Ime(_)
            | WebViewInput::Edit(
                WebViewEdit::Copy
                | WebViewEdit::Cut
                | WebViewEdit::SelectAll
                | WebViewEdit::Undo
                | WebViewEdit::Redo,
            ) => Err(WebViewError::Unsupported),
            WebViewInput::Edit(WebViewEdit::Paste) => Err(WebViewError::Unsupported),
            WebViewInput::Paste(_) => Err(WebViewError::Unsupported),
            _ => Err(WebViewError::Unsupported),
        }
    }

    fn set_accelerator_chords(
        &self,
        chords: &[ui_core::input::shortcut::KeyChord],
    ) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        *self.accelerator_chords.borrow_mut() = chords.iter().copied().collect();
        Ok(())
    }

    fn set_context_menu_mode(&self, mode: WebViewContextMenuMode) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        self.context_menu_mode.set(mode);
        Ok(())
    }

    fn respond(&self, response: WebViewResponse) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        if !self
            .native_requests
            .borrow()
            .contains_key(&response.request.serial)
        {
            return Err(WebViewError::Unsupported);
        }
        self.requests.borrow_mut().complete(&response)?;
        let native = self
            .native_requests
            .borrow_mut()
            .remove(&response.request.serial)
            .ok_or(WebViewError::Unsupported)?;
        complete_native_request(native, &response.result)
    }

    fn poll_update(&self, context: &mut std::task::Context<'_>) -> Poll<Result<(), WebViewError>> {
        if !self.event_queue.borrow().is_empty() || self.frame.borrow().is_some() {
            return Poll::Ready(Ok(()));
        }
        if self.closed.get() {
            return Poll::Ready(Err(WebViewError::Closed));
        }
        *self.waker.borrow_mut() = Some(context.waker().clone());
        Poll::Pending
    }

    fn take_frame(&self) -> Option<WebViewFrame> {
        self.frame.borrow_mut().take()
    }

    fn take_events(&self) -> Vec<WebViewEvent> {
        self.event_queue.borrow_mut().drain()
    }

    fn close(&self) {
        let was_closed = self.closed.get();
        if !was_closed {
            self.fail_operations(WebViewError::Closed);
            self.cancel_requests();
            self.handled_accelerators.borrow_mut().clear();
            if let Err(error) = self.cancel_pointer() {
                log::warn!("cancel WebView2 pointer before close: {error}");
            }
        }
        self.close_native();
        self.target.borrow_mut().take();
        self.frame.borrow_mut().take();
        if was_closed {
            return;
        }
        self.closed.set(true);
        self.push_event(WebViewEvent::Closed);
    }
}

impl WebViewSurface for WebView2Browser {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn visual(&self) -> Option<ui_core::ExternalVisualId> {
        self.native
            .borrow()
            .as_ref()
            .map(|native| native.target.id())
    }
}

struct VisualSurface {
    target: ui_core::ExternalVisualId,
}

impl WebViewSurface for VisualSurface {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn visual(&self) -> Option<ui_core::ExternalVisualId> {
        Some(self.target)
    }
}

impl Drop for WebView2Browser {
    fn drop(&mut self) {
        if !self.closed.get() {
            self.close_native();
            self.target.borrow_mut().take();
        }
    }
}

fn start_environment(inner: &Rc<RuntimeInner>) -> Result<(), WebViewError> {
    let runtime = Rc::downgrade(inner);
    let callback = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |status, environment| {
            let Some(runtime) = runtime.upgrade() else {
                return Ok(());
            };
            if let Err(error) = status {
                *runtime.environment.borrow_mut() =
                    EnvironmentState::Failed(format!("create WebView2 environment: {error}"));
                runtime.fail_waiting("create WebView2 environment");
                return Ok(());
            }
            let Some(environment) = environment else {
                *runtime.environment.borrow_mut() =
                    EnvironmentState::Failed(String::from("WebView2 returned no environment"));
                runtime.fail_waiting("WebView2 returned no environment");
                return Ok(());
            };
            *runtime.environment.borrow_mut() = EnvironmentState::Ready(environment.clone());
            let waiting: Vec<Rc<WebView2Browser>> = runtime
                .waiting
                .borrow_mut()
                .drain(..)
                .filter_map(|view| view.upgrade())
                .collect();
            for view in waiting {
                view.start(environment.clone());
            }
            Ok(())
        },
    ));
    let browser_folder = inner.options.browser_executable_folder.as_deref().map(wide);
    let user_data_folder = inner.options.user_data_folder.as_deref().ok_or_else(|| {
        WebViewError::Unavailable(String::from("WebView2 user data folder is unavailable"))
    })?;
    let user_data_folder = wide(user_data_folder);
    let browser_pointer = browser_folder
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    let callback_pointer = Interface::as_raw(&callback);
    let status = unsafe {
        (inner.loader.create_environment)(
            browser_pointer,
            user_data_folder.as_ptr(),
            std::ptr::null_mut(),
            callback_pointer,
        )
    };
    if status.is_err() {
        let reason = format!(
            "create WebView2 environment: {}",
            windows::core::Error::from(status)
        );
        *inner.environment.borrow_mut() = EnvironmentState::Failed(reason.clone());
        return Err(WebViewError::Unavailable(reason));
    }
    Ok(())
}

impl RuntimeInner {
    fn fail_waiting(&self, reason: &str) {
        let waiting: Vec<Rc<WebView2Browser>> = self
            .waiting
            .borrow_mut()
            .drain(..)
            .filter_map(|view| view.upgrade())
            .collect();
        for view in waiting {
            view.fail(reason.to_owned());
        }
    }
}

fn loader(explicit: Option<&Path>) -> Result<&'static Loader, WebViewError> {
    static LOADER: OnceLock<Result<Loader, String>> = OnceLock::new();
    LOADER
        .get_or_init(|| load_loader(explicit).map_err(|error| error.to_string()))
        .as_ref()
        .map_err(|error| WebViewError::Unavailable(error.clone()))
}

fn load_loader(explicit: Option<&Path>) -> Result<Loader, WebViewError> {
    let configured = std::env::var_os(LOADER_ENVIRONMENT).map(PathBuf::from);
    let executable_directory = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let mut candidates = Vec::new();
    let mut failures = Vec::new();
    if let Some(path) = explicit {
        candidates.push(path.to_path_buf());
    }
    if let Some(path) = configured {
        candidates.push(path);
    }
    match LOADER_ASSET.materialize() {
        Ok(path) => candidates.push(path),
        Err(error) => failures.push(format!("framework asset: {error}")),
    }
    if let Some(directory) = executable_directory {
        candidates.push(directory.join(LOADER_NAME));
    }
    let mut module = None;
    for candidate in candidates {
        let path = wide(&candidate);
        match unsafe {
            LoadLibraryExW(
                PCWSTR::from_raw(path.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        } {
            Ok(loaded) => {
                module = Some(loaded);
                break;
            }
            Err(error) => failures.push(format!("{}: {error}", candidate.display())),
        }
    }
    let module = module.ok_or_else(|| {
        WebViewError::Unavailable(format!(
            "WebView2Loader.dll was not found; searched: {}",
            failures.join("; ")
        ))
    })?;
    let create_environment: CreateEnvironment =
        symbol(module, b"CreateCoreWebView2EnvironmentWithOptions\0")?;
    let available_version: AvailableVersion =
        symbol(module, b"GetAvailableCoreWebView2BrowserVersionString\0")?;
    let mut version = PWSTR::null();
    let status = unsafe { available_version(std::ptr::null(), &mut version) };
    if status.is_err() || version.is_null() {
        // SAFETY: the module stays loaded for the process; no loader export remains in use.
        let _ = unsafe { windows::Win32::Foundation::FreeLibrary(module) };
        return Err(WebViewError::Unavailable(format!(
            "the WebView2 Runtime is not installed: {}",
            windows::core::Error::from(status)
        )));
    }
    let browser_version = take_pwstr(version);
    Ok(Loader {
        _module: module,
        create_environment,
        _available_version: available_version,
        _browser_version: browser_version,
    })
}

fn symbol<Function>(module: HMODULE, name: &'static [u8]) -> Result<Function, WebViewError>
where
    Function: Copy,
{
    let address = unsafe { GetProcAddress(module, PCSTR::from_raw(name.as_ptr())) };
    match address {
        Some(address) => Ok(unsafe { std::mem::transmute_copy(&address) }),
        None => Err(WebViewError::Unavailable(format!(
            "WebView2Loader.dll has no {} export",
            String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])
        ))),
    }
}

fn default_user_data_folder() -> PathBuf {
    if let Some(configured) = std::env::var_os("UI_WEBVIEW_WEBVIEW2_DATA") {
        return PathBuf::from(configured);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join("UIWebView")
            .join("WebView2")
            .join(executable_profile());
    }
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("UIWebView-WebView2")
        .join(executable_profile())
}

fn executable_profile() -> OsString {
    let Some(name) = std::env::current_exe()
        .ok()
        .and_then(|path| path.file_stem().map(OsString::from))
    else {
        return OsString::from("default");
    };
    let Some(name_text) = name.to_str() else {
        return name;
    };
    let Some((stem, suffix)) = name_text.rsplit_once('-') else {
        return name;
    };
    if suffix.len() >= 16 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        OsString::from(stem)
    } else {
        name
    }
}

fn wide(path: impl AsRef<Path>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;
    path.as_ref()
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn take_pwstr(value: PWSTR) -> String {
    if value.is_null() {
        return String::new();
    }
    let mut length = 0usize;
    // SAFETY: WebView2 returns a NUL-terminated CoTaskMem allocation.
    while unsafe { *value.0.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the length is bounded by the allocation's NUL terminator.
    let string = unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(value.0, length)) };
    // SAFETY: the pointer came from WebView2/CoTaskMemAlloc and is consumed once here.
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    string
}

fn wide_text(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn webview2_string(
    read: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>,
) -> Result<String, WebViewError> {
    let mut value = PWSTR::null();
    read(&mut value)
        .map_err(|error| WebViewError::Backend(format!("WebView2 cookie string: {error}")))?;
    Ok(take_pwstr(value))
}

fn webview2_cookies(cookies: &ICoreWebView2CookieList) -> Result<Vec<WebViewCookie>, WebViewError> {
    let mut count = 0;
    unsafe { cookies.Count(&mut count) }
        .map_err(|error| WebViewError::Backend(format!("WebView2 cookie count: {error}")))?;
    let mut values = Vec::with_capacity(count as usize);
    for index in 0..count {
        let cookie = unsafe { cookies.GetValueAtIndex(index) }.map_err(|error| {
            WebViewError::Backend(format!("WebView2 cookie at index {index}: {error}"))
        })?;
        values.push(webview2_cookie(&cookie)?);
    }
    Ok(values)
}

fn webview2_cookie(cookie: &ICoreWebView2Cookie) -> Result<WebViewCookie, WebViewError> {
    let name = webview2_string(|value| unsafe { cookie.Name(value) })?;
    let value = webview2_string(|output| unsafe { cookie.Value(output) })?;
    let domain = webview2_string(|output| unsafe { cookie.Domain(output) })?;
    let path = webview2_string(|output| unsafe { cookie.Path(output) })?;
    let mut http_only = BOOL(0);
    unsafe { cookie.IsHttpOnly(&mut http_only) }.map_err(|error| {
        WebViewError::Backend(format!("WebView2 HttpOnly cookie flag: {error}"))
    })?;
    let mut secure = BOOL(0);
    unsafe { cookie.IsSecure(&mut secure) }
        .map_err(|error| WebViewError::Backend(format!("WebView2 secure cookie flag: {error}")))?;
    let mut session = BOOL(0);
    unsafe { cookie.IsSession(&mut session) }
        .map_err(|error| WebViewError::Backend(format!("WebView2 session cookie flag: {error}")))?;
    let expires = if session.as_bool() {
        None
    } else {
        let mut expires = 0.0;
        unsafe { cookie.Expires(&mut expires) }
            .map_err(|error| WebViewError::Backend(format!("WebView2 cookie expiry: {error}")))?;
        system_time_from_webview2_expires(expires)
    };
    let mut same_site = COREWEBVIEW2_COOKIE_SAME_SITE_KIND::default();
    unsafe { cookie.SameSite(&mut same_site) }
        .map_err(|error| WebViewError::Backend(format!("WebView2 cookie SameSite: {error}")))?;
    let same_site = if same_site == COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE {
        Some(CookieSameSite::NoRestriction)
    } else if same_site == COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX {
        Some(CookieSameSite::Lax)
    } else if same_site == COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT {
        Some(CookieSameSite::Strict)
    } else {
        None
    };
    Ok(WebViewCookie {
        name,
        value,
        domain: (!domain.is_empty()).then_some(domain),
        path: (!path.is_empty()).then_some(path),
        secure: secure.as_bool(),
        http_only: http_only.as_bool(),
        same_site,
        expires,
    })
}

fn cookie_scope_from_url(url: &str) -> Result<(String, String), WebViewError> {
    let (_, rest) = url
        .split_once(':')
        .ok_or_else(|| WebViewError::Backend("cookie URL has no scheme".into()))?;
    let rest = rest
        .strip_prefix("//")
        .ok_or_else(|| WebViewError::Backend("cookie URL has no authority".into()))?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, authority)| authority);
    let host = if let Some(host) = authority.strip_prefix('[') {
        host.split_once(']')
            .map(|(host, _)| host)
            .ok_or_else(|| WebViewError::Backend("invalid IPv6 cookie URL".into()))?
    } else {
        authority
            .rsplit_once(':')
            .filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit()))
            .map_or(authority, |(host, _)| host)
    };
    if host.is_empty() {
        return Err(WebViewError::Backend("cookie URL has an empty host".into()));
    }
    let path = &rest[authority_end..];
    let path_end = path.find(['?', '#']).unwrap_or(path.len());
    let path = &path[..path_end];
    let default_path = if !path.starts_with('/') {
        "/"
    } else if let Some(slash) = path.rfind('/').filter(|slash| *slash > 0) {
        &path[..slash]
    } else {
        "/"
    };
    Ok((host.to_owned(), default_path.to_owned()))
}

fn system_time_from_webview2_expires(expires: f64) -> Option<SystemTime> {
    if !expires.is_finite() || expires < 0.0 {
        return None;
    }
    let duration = Duration::try_from_secs_f64(expires).ok()?;
    UNIX_EPOCH.checked_add(duration)
}

fn system_time_to_webview2_expires(time: SystemTime) -> Result<f64, WebViewError> {
    let expires = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs_f64(),
        Err(error) => -error.duration().as_secs_f64(),
    };
    if expires.is_finite() {
        Ok(expires)
    } else {
        Err(WebViewError::Backend(
            "cookie expiry is out of WebView2's range".into(),
        ))
    }
}

fn scaled_signed(value: f32, scale: f32) -> i32 {
    (value * scale)
        .round()
        .clamp(i32::MIN as f32, i32::MAX as f32) as i32
}

fn mouse_modifiers(modifiers: WebViewModifiers) -> COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS {
    let mut result = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE;
    if modifiers.shift {
        result |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_SHIFT;
    }
    if modifiers.control {
        result |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_CONTROL;
    }
    if modifiers.left_button {
        result |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON;
    }
    if modifiers.middle_button {
        result |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_MIDDLE_BUTTON;
    }
    if modifiers.right_button {
        result |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON;
    }
    result
}

fn mouse_button_kind(
    button: WebViewButton,
    pressed: bool,
    clicks: u8,
) -> COREWEBVIEW2_MOUSE_EVENT_KIND {
    match (button, pressed, clicks > 1) {
        (WebViewButton::Left, true, false) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
        (WebViewButton::Left, true, true) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOUBLE_CLICK,
        (WebViewButton::Left, false, _) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
        (WebViewButton::Middle, true, false) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN,
        (WebViewButton::Middle, true, true) => {
            COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOUBLE_CLICK
        }
        (WebViewButton::Middle, false, _) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP,
        (WebViewButton::Right, true, false) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
        (WebViewButton::Right, true, true) => {
            COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOUBLE_CLICK
        }
        (WebViewButton::Right, false, _) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
    }
}

fn wheel_data(delta: f32) -> u32 {
    let units = (delta / 48.0 * 120.0)
        .round()
        .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    (i32::from(-units) as u32) & 0xffff
}

fn cursor_shape(cursor: HCURSOR) -> Option<CursorShape> {
    let system_cursors = [
        (IDC_IBEAM, CursorShape::Text),
        (IDC_CROSS, CursorShape::Crosshair),
        (IDC_HAND, CursorShape::PointingHand),
        (IDC_SIZEALL, CursorShape::Move),
        (IDC_NO, CursorShape::NotAllowed),
        (IDC_SIZEWE, CursorShape::ResizeHorizontal),
        (IDC_SIZENS, CursorShape::ResizeVertical),
        (IDC_SIZENWSE, CursorShape::ResizeDiagonalDownRight),
        (IDC_SIZENESW, CursorShape::ResizeDiagonalUpRight),
        (IDC_WAIT, CursorShape::Arrow),
        (IDC_UPARROW, CursorShape::Arrow),
        (IDC_ARROW, CursorShape::Arrow),
    ];
    for (name, shape) in system_cursors {
        if let Ok(system) = unsafe { LoadCursorW(None, name) }
            && system == cursor
        {
            return Some(shape);
        }
    }
    None
}

fn cursor_hotspot(cursor: HCURSOR) -> Option<(u32, u32)> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(HICON(cursor.0), &mut info) }.ok()?;
    let hotspot = (
        u32::try_from(info.xHotspot).ok(),
        u32::try_from(info.yHotspot).ok(),
    );
    if !info.hbmColor.is_invalid() {
        let _ = unsafe { DeleteObject(HGDIOBJ(info.hbmColor.0)) };
    }
    if !info.hbmMask.is_invalid() {
        let _ = unsafe { DeleteObject(HGDIOBJ(info.hbmMask.0)) };
    }
    match hotspot {
        (Some(x), Some(y)) => Some((x, y)),
        _ => None,
    }
}
