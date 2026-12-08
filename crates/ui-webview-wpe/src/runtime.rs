use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, OsString, c_char, c_double, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant, SystemTime};

use ui_core::foundation::collections::FastMap;
use ui_core::menu::MenuItem;
use ui_core::render::draw::{ImageEntry, ImageSource, Sampling};
use ui_core::{Id, Point, Waker as HostWaker};
use ui_gpu_egl::DmaBufDesc;
use ui_gpu_egl::external::DmaBufCopier;
use ui_webview::{
    ClipboardCapabilities, ContextMenuRequest, CookieCapabilities, CookieFilter, CookieSameSite,
    CookieSetRequest, CursorCapabilities, DialogCapabilities, FocusCapabilities, ImeCapabilities,
    KeyboardCapabilities, KeyboardDelivery, PendingWebViewOperations, PendingWebViewRequests,
    PopupDisposition, PopupRequest, WebView, WebViewButton, WebViewCapabilities, WebViewCarrier,
    WebViewContextMenuMode, WebViewCookie, WebViewCursor, WebViewCursorImage, WebViewEdit,
    WebViewError, WebViewEvent, WebViewEventQueue, WebViewFrame, WebViewHost, WebViewId,
    WebViewInput, WebViewModifiers, WebViewOperationId, WebViewOperationResult, WebViewOptions,
    WebViewRect, WebViewRequest, WebViewResponse, WebViewResponseResult, WebViewSurface,
    WebViewViewport,
};

const SERVICE_INTERVAL: Duration = Duration::from_millis(16);
const MODIFIER_SHIFT: u32 = 1 << 0;
const MODIFIER_CONTROL: u32 = 1 << 1;
const MODIFIER_ALT: u32 = 1 << 2;
const MODIFIER_META: u32 = 1 << 3;
const MODIFIER_POINTER_LEFT: u32 = 1 << 4;
const MODIFIER_POINTER_MIDDLE: u32 = 1 << 5;
const MODIFIER_POINTER_RIGHT: u32 = 1 << 6;
const BUTTON_LEFT: u32 = 1;
const BUTTON_MIDDLE: u32 = 2;
const BUTTON_RIGHT: u32 = 3;
const SCROLL_SOURCE_UNKNOWN: c_uint = 0;
const SCROLL_SOURCE_WHEEL: c_uint = 1;
const SCROLL_SOURCE_WHEEL_TILT: c_uint = 2;
const SCROLL_SOURCE_FINGER: c_uint = 3;
const SCROLL_SOURCE_CONTINUOUS: c_uint = 4;
const SCROLL_PRECISION_UNKNOWN: c_uint = 0;
const SCROLL_PRECISION_DISCRETE: c_uint = 1;
const SCROLL_PRECISION_PRECISE: c_uint = 2;

#[repr(C)]
struct WpeRuntime {
    _private: [u8; 0],
}

#[repr(C)]
struct WpeBrowser {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WpeCallbacks {
    frame_rendered: unsafe extern "C" fn(
        owner: *mut c_void,
        width: c_int,
        height: c_int,
        format: u32,
        plane_count: u32,
        file_descriptor: c_int,
        offset: u32,
        stride: u32,
        modifier: u64,
    ),
    loading_changed: unsafe extern "C" fn(owner: *mut c_void, loading: c_int),
    load_failed:
        unsafe extern "C" fn(owner: *mut c_void, uri: *const c_char, reason: *const c_char),
    process_failed: unsafe extern "C" fn(owner: *mut c_void, reason: *const c_char),
    popup_requested: unsafe extern "C" fn(
        owner: *mut c_void,
        uri: *const c_char,
        target_frame_name: *const c_char,
        user_gesture: c_int,
    ),
    page_focus_changed: unsafe extern "C" fn(owner: *mut c_void, focused: c_int),
    ime_caret_changed:
        unsafe extern "C" fn(owner: *mut c_void, x: c_int, y: c_int, width: c_int, height: c_int),
    ime_purpose_changed: unsafe extern "C" fn(owner: *mut c_void, purpose: c_int),
    ime_surrounding_changed: unsafe extern "C" fn(
        owner: *mut c_void,
        text: *const c_char,
        cursor: c_uint,
        anchor: c_uint,
    ),
    cursor_named: unsafe extern "C" fn(owner: *mut c_void, name: *const c_char),
    cursor_custom: unsafe extern "C" fn(
        owner: *mut c_void,
        pixels: *const u8,
        size: usize,
        width: c_uint,
        height: c_uint,
        stride: c_uint,
        hotspot_x: c_uint,
        hotspot_y: c_uint,
    ),
    cursor_hidden: unsafe extern "C" fn(owner: *mut c_void),
    clipboard_write: unsafe extern "C" fn(owner: *mut c_void, text: *const c_char),
    context_menu: unsafe extern "C" fn(
        owner: *mut c_void,
        handle: u64,
        x: c_int,
        y: c_int,
        items: *const WpeContextMenuItem,
        item_count: usize,
    ),
    requested: unsafe extern "C" fn(
        owner: *mut c_void,
        handle: u64,
        kind: c_int,
        mode: c_int,
        primary: *const c_char,
        secondary: *const c_char,
        origin: *const c_char,
        values: *const *const c_char,
        value_count: usize,
    ),
    pointer_lock_changed: unsafe extern "C" fn(owner: *mut c_void, locked: c_int),
    focus_move_requested: unsafe extern "C" fn(owner: *mut c_void, next: c_int),
    cookie_completed: unsafe extern "C" fn(
        owner: *mut c_void,
        operation: u64,
        success: c_int,
        error: *const c_char,
        cookies: *const WpeCookie,
        cookie_count: usize,
    ),
    closed: unsafe extern "C" fn(owner: *mut c_void),
}

#[repr(C)]
struct WpeContextMenuItem {
    id: u64,
    parent: u64,
    label: *const c_char,
    kind: c_int,
    enabled: c_int,
    checked: c_int,
}

#[repr(C)]
struct WpeCookie {
    name: *const c_char,
    value: *const c_char,
    domain: *const c_char,
    path: *const c_char,
    secure: c_int,
    http_only: c_int,
    has_expires: c_int,
    expires: i64,
    same_site: c_int,
}

unsafe extern "C" {
    fn ui_webview_wpe_display_new(
        data_directory: *const c_char,
        cache_directory: *const c_char,
        error_message: *mut *mut c_char,
    ) -> *mut WpeRuntime;
    fn ui_webview_wpe_display_free(runtime: *mut WpeRuntime);
    fn ui_webview_wpe_browser_new(
        runtime: *mut WpeRuntime,
        callbacks: *const WpeCallbacks,
        owner: *mut c_void,
        error_message: *mut *mut c_char,
    ) -> *mut WpeBrowser;
    fn ui_webview_wpe_browser_navigate(browser: *mut WpeBrowser, uri: *const c_char);
    fn ui_webview_wpe_browser_resize(
        browser: *mut WpeBrowser,
        width: c_int,
        height: c_int,
        scale: c_double,
    );
    fn ui_webview_wpe_browser_set_visible(browser: *mut WpeBrowser, visible: c_int);
    fn ui_webview_wpe_browser_set_focus(browser: *mut WpeBrowser, focused: c_int);
    fn ui_webview_wpe_browser_set_modifiers(browser: *mut WpeBrowser, bits: u32);
    fn ui_webview_wpe_browser_pointer_move(
        browser: *mut WpeBrowser,
        x: c_double,
        y: c_double,
        leave: c_int,
    );
    fn ui_webview_wpe_browser_pointer_motion(
        browser: *mut WpeBrowser,
        delta_x: c_double,
        delta_y: c_double,
    );
    fn ui_webview_wpe_browser_pointer_cancel(browser: *mut WpeBrowser);
    fn ui_webview_wpe_browser_pointer_button(
        browser: *mut WpeBrowser,
        x: c_double,
        y: c_double,
        button: c_uint,
        pressed: c_int,
        press_count: c_uint,
    );
    fn ui_webview_wpe_browser_scroll(
        browser: *mut WpeBrowser,
        x: c_double,
        y: c_double,
        delta_x: c_double,
        delta_y: c_double,
        time: c_uint,
        has_time: c_int,
        source: c_uint,
        precision: c_uint,
        stop: c_int,
    );
    fn ui_webview_wpe_browser_key(browser: *mut WpeBrowser, keyval: c_uint, pressed: c_int);
    fn ui_webview_wpe_browser_unicode_key(browser: *mut WpeBrowser, character: u32, pressed: c_int);
    fn ui_webview_wpe_browser_text(browser: *mut WpeBrowser, text: *const c_char);
    fn ui_webview_wpe_browser_copy(browser: *mut WpeBrowser) -> c_int;
    fn ui_webview_wpe_browser_cut(browser: *mut WpeBrowser) -> c_int;
    fn ui_webview_wpe_browser_paste(browser: *mut WpeBrowser) -> c_int;
    fn ui_webview_wpe_browser_select_all(browser: *mut WpeBrowser) -> c_int;
    fn ui_webview_wpe_browser_undo(browser: *mut WpeBrowser) -> c_int;
    fn ui_webview_wpe_browser_redo(browser: *mut WpeBrowser) -> c_int;
    fn ui_webview_wpe_browser_ime(
        browser: *mut WpeBrowser,
        commit: *const c_char,
        preedit: *const c_char,
        cursor: c_uint,
        active: c_int,
        delete_before: c_uint,
        delete_after: c_uint,
    );
    fn ui_webview_wpe_browser_paste_text(browser: *mut WpeBrowser, text: *const c_char);
    fn ui_webview_wpe_browser_evaluate(
        browser: *mut WpeBrowser,
        script: *const c_char,
        length: isize,
    );
    fn ui_webview_wpe_browser_set_context_menu_mode(browser: *mut WpeBrowser, host: c_int);
    fn ui_webview_wpe_browser_read_cookies(
        browser: *mut WpeBrowser,
        operation: u64,
        url: *const c_char,
    ) -> c_int;
    fn ui_webview_wpe_browser_set_cookie(
        browser: *mut WpeBrowser,
        operation: u64,
        url: *const c_char,
        name: *const c_char,
        value: *const c_char,
        domain: *const c_char,
        path: *const c_char,
        secure: c_int,
        http_only: c_int,
        same_site: c_int,
        has_expires: c_int,
        expires: i64,
    ) -> c_int;
    fn ui_webview_wpe_browser_clear_cookies(
        browser: *mut WpeBrowser,
        operation: u64,
        url: *const c_char,
        name: *const c_char,
    ) -> c_int;
    fn ui_webview_wpe_browser_respond(
        browser: *mut WpeBrowser,
        handle: u64,
        accepted: c_int,
        text: *const c_char,
        command: u64,
        paths: *const *const c_char,
        path_count: usize,
        context_menu_response: c_int,
    ) -> c_int;
    fn ui_webview_wpe_browser_cancel_requests(browser: *mut WpeBrowser);
    fn ui_webview_wpe_browser_poll(browser: *mut WpeBrowser);
    fn ui_webview_wpe_browser_close(browser: *mut WpeBrowser);
    fn ui_webview_wpe_browser_free(browser: *mut WpeBrowser);
    fn ui_webview_wpe_pump() -> c_int;
    fn ui_webview_wpe_free(string: *mut c_char);
}

static CALLBACKS: WpeCallbacks = WpeCallbacks {
    frame_rendered,
    loading_changed,
    load_failed,
    process_failed,
    popup_requested,
    page_focus_changed,
    ime_caret_changed,
    ime_purpose_changed,
    ime_surrounding_changed,
    cursor_named,
    cursor_custom,
    cursor_hidden,
    clipboard_write,
    context_menu,
    requested,
    pointer_lock_changed,
    focus_move_requested,
    cookie_completed,
    closed,
};

/// WPE uses the distribution's WebKit runtime. Framework discovery supplies the
/// injected-bundle path for relocatable builds without making applications do it.
pub struct WpeOptions {
    helpers: Option<PathBuf>,
    data_directory: PathBuf,
    cache_directory: PathBuf,
}

impl WpeOptions {
    pub fn discover() -> Result<Self, WebViewError> {
        let root = std::env::var_os("UI_WEBVIEW_WPE_ROOT").map(PathBuf::from);
        let helpers = root
            .map(|root| root.join("usr/lib/wpe-webkit-2.0"))
            .or_else(|| option_env!("UI_WEBVIEW_WPE_BUILD_HELPERS").map(PathBuf::from));
        if let Some(helpers) = &helpers {
            let injected_bundle = helpers.join("injected-bundle");
            if std::env::var_os("WEBKIT_INJECTED_BUNDLE_PATH").is_none() {
                // WPE child helpers are normally found beside the system library. A
                // relocatable SDK needs this explicit path before the first WebView.
                // SAFETY: discovery runs on the UI thread before WPE starts helpers.
                unsafe {
                    std::env::set_var("WEBKIT_INJECTED_BUNDLE_PATH", injected_bundle);
                }
            }
        }
        let data_directory = std::env::var_os("UI_WEBVIEW_WPE_DATA")
            .map(PathBuf::from)
            .map(Ok)
            .unwrap_or_else(|| xdg_directory("XDG_DATA_HOME", ".local/share"))?;
        let cache_directory = std::env::var_os("UI_WEBVIEW_WPE_CACHE")
            .map(PathBuf::from)
            .map(Ok)
            .unwrap_or_else(|| xdg_directory("XDG_CACHE_HOME", ".cache"))?;
        Ok(Self {
            helpers,
            data_directory,
            cache_directory,
        })
    }
}

fn xdg_directory(variable: &str, home_suffix: &str) -> Result<PathBuf, WebViewError> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(home_suffix)))
        .map(|directory| {
            directory
                .join("ui")
                .join("webview-wpe")
                .join(executable_profile())
        })
        .ok_or_else(|| {
            WebViewError::Unavailable(format!(
                "{variable} and HOME are unset; set UI_WEBVIEW_WPE_DATA and UI_WEBVIEW_WPE_CACHE"
            ))
        })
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

/// One process-wide WPE display and GLib main context. Views are UI-thread only.
pub struct WpeWebViews {
    display: Display,
    views: RefCell<Vec<Weak<ViewState>>>,
    wake: Arc<dyn HostWaker>,
    copier: Rc<DmaBufCopier>,
    next_pump: Cell<Instant>,
    next_id: Cell<u64>,
}

impl WpeWebViews {
    pub fn open(
        options: WpeOptions,
        wake: Arc<dyn HostWaker>,
    ) -> Result<Rc<dyn WebViewHost>, WebViewError> {
        crate::runtime::ensure_runtime_helpers(options.helpers.as_deref())?;
        std::fs::create_dir_all(&options.data_directory).map_err(|error| {
            WebViewError::Unavailable(format!(
                "create WPE data directory {}: {error}",
                options.data_directory.display()
            ))
        })?;
        std::fs::create_dir_all(&options.cache_directory).map_err(|error| {
            WebViewError::Unavailable(format!(
                "create WPE cache directory {}: {error}",
                options.cache_directory.display()
            ))
        })?;
        let copier = DmaBufCopier::open().map_err(|error| {
            WebViewError::Unavailable(format!("WPE needs a dma-buf capable GPU: {error}"))
        })?;
        let display = Display::open(&options.data_directory, &options.cache_directory)?;
        Ok(Rc::new(Self {
            display,
            views: RefCell::new(Vec::new()),
            wake,
            copier: Rc::new(copier),
            next_pump: Cell::new(Instant::now()),
            next_id: Cell::new(1),
        }))
    }
}

fn ensure_runtime_helpers(bundle: Option<&std::path::Path>) -> Result<(), WebViewError> {
    let Some(bundle) = bundle else {
        return Ok(());
    };
    if !bundle.is_dir() {
        return Err(WebViewError::Unavailable(format!(
            "WPE helper directory does not exist: {}",
            bundle.display()
        )));
    }
    for helper in ["WPEWebProcess", "WPENetworkProcess", "WPEGPUProcess"] {
        let path = bundle.join(helper);
        if !path.is_file() {
            return Err(WebViewError::Unavailable(format!(
                "WPE helper is missing: {}",
                path.display()
            )));
        }
    }
    let injected_bundle = bundle.join("injected-bundle/libWPEInjectedBundle.so");
    if !injected_bundle.is_file() {
        return Err(WebViewError::Unavailable(format!(
            "WPE injected bundle is missing: {}",
            injected_bundle.display()
        )));
    }
    Ok(())
}

impl WebViewHost for WpeWebViews {
    fn capabilities(&self) -> WebViewCapabilities {
        WebViewCapabilities {
            carrier: WebViewCarrier::Texture,
            keyboard: Some(KeyboardCapabilities {
                delivery: KeyboardDelivery::Forwarded,
                named_keys: true,
                committed_text: true,
            }),
            focus: Some(FocusCapabilities {
                reports_page_focus: true,
                engine_handoff: true,
                pointer_lock: true,
            }),
            ime: Some(ImeCapabilities {
                delivery: KeyboardDelivery::Forwarded,
                preedit: true,
                delete_surrounding: true,
                surrounding_text: true,
                purpose_and_hints: true,
                caret_geometry: true,
            }),
            cursor: Some(CursorCapabilities {
                named_shapes: true,
                custom_images: true,
                hidden: true,
            }),
            clipboard: Some(ClipboardCapabilities {
                read_text: true,
                write_text: true,
                read_bytes: false,
                write_bytes: false,
                change_count: true,
            }),
            cookies: Some(CookieCapabilities {
                read: true,
                named_read: true,
                write: true,
                clear: true,
                clear_all: true,
                http_only: true,
            }),
            drag_drop: Some(ui_webview::DragDropCapabilities {
                page_source: true,
                page_target: true,
                custom_image: true,
            }),
            dialogs: Some(DialogCapabilities {
                javascript: true,
                file_chooser: false,
                permissions: true,
            }),
            accessibility: None,
        }
    }

    fn create(&self, options: WebViewOptions) -> Result<Rc<dyn WebView>, WebViewError> {
        options.viewport.validate()?;
        let id = WebViewId(self.next_id.get());
        self.next_id.set(self.next_id.get().wrapping_add(1).max(1));
        let state = Rc::new(ViewState {
            id,
            size: Cell::new(options.viewport),
            runtime: Cell::new(std::ptr::null_mut()),
            copier: Rc::clone(&self.copier),
            wake: Arc::clone(&self.wake),
            frame: RefCell::new(None),
            events: RefCell::new(WebViewEventQueue::new()),
            requests: RefCell::new(PendingWebViewRequests::new(id)),
            native_requests: RefCell::new(FastMap::default()),
            operations: RefCell::new(PendingWebViewOperations::new(id)),
            cookie_operations: RefCell::new(FastMap::default()),
            waiter: RefCell::new(None),
            last_frame: RefCell::new(None),
            closed: Cell::new(false),
            modifiers: Cell::new(WebViewModifiers::default()),
            pointer_locked: Cell::new(false),
        });
        let mut error = std::ptr::null_mut();
        let runtime = unsafe {
            ui_webview_wpe_browser_new(
                self.display.raw,
                &CALLBACKS,
                Rc::as_ptr(&state).cast_mut().cast(),
                &mut error,
            )
        };
        if runtime.is_null() {
            return Err(WebViewError::Backend(take_error(error)));
        }
        state.runtime.set(runtime);
        state.resize(options.viewport)?;
        state.set_visible(true)?;
        state.navigate(&options.url)?;
        self.views
            .borrow_mut()
            .retain(|view| view.strong_count() > 0);
        self.views.borrow_mut().push(Rc::downgrade(&state));
        Ok(Rc::new(WpeView { state }))
    }

    fn pump(&self) {
        // WPE schedules WebKit IPC and GLib work on the UI thread's default context.
        unsafe {
            ui_webview_wpe_pump();
        }
        for state in self.views.borrow().iter().filter_map(Weak::upgrade) {
            if state.closed.get() {
                state.release_runtime();
                continue;
            }
            let runtime = state.runtime.get();
            if !runtime.is_null() {
                unsafe {
                    ui_webview_wpe_browser_poll(runtime);
                }
            }
        }
        self.next_pump.set(
            Instant::now()
                .checked_add(SERVICE_INTERVAL)
                .unwrap_or_else(Instant::now),
        );
    }

    fn next_deadline(&self) -> Option<Instant> {
        (!self.is_idle()).then(|| self.next_pump.get())
    }

    fn close_all(&self) {
        let mut views = self.views.borrow_mut();
        for state in views.iter().filter_map(Weak::upgrade) {
            state.close();
        }
        views.clear();
    }

    fn is_idle(&self) -> bool {
        let mut views = self.views.borrow_mut();
        views.retain(|view| view.strong_count() > 0);
        !views
            .iter()
            .filter_map(Weak::upgrade)
            .any(|state| !state.closed.get())
    }
}

impl Drop for WpeWebViews {
    fn drop(&mut self) {
        self.close_all();
    }
}

struct Display {
    raw: *mut WpeRuntime,
}

impl Display {
    fn open(data_directory: &Path, cache_directory: &Path) -> Result<Self, WebViewError> {
        let data_directory = wpe_path(data_directory, "data")?;
        let cache_directory = wpe_path(cache_directory, "cache")?;
        let mut error = std::ptr::null_mut();
        let raw = unsafe {
            ui_webview_wpe_display_new(
                data_directory.as_ptr(),
                cache_directory.as_ptr(),
                &mut error,
            )
        };
        if raw.is_null() {
            return Err(WebViewError::Backend(take_error(error)));
        }
        Ok(Self { raw })
    }
}

fn wpe_path(path: &Path, kind: &str) -> Result<CString, WebViewError> {
    let path = path.to_str().ok_or_else(|| {
        WebViewError::Unavailable(format!("WPE {kind} directory is not valid UTF-8"))
    })?;
    CString::new(path)
        .map_err(|_| WebViewError::Unavailable(format!("WPE {kind} directory contains a NUL byte")))
}

impl Drop for Display {
    fn drop(&mut self) {
        unsafe {
            ui_webview_wpe_display_free(self.raw);
        }
    }
}

struct WpeView {
    state: Rc<ViewState>,
}

impl WebView for WpeView {
    fn id(&self) -> WebViewId {
        self.state.id
    }

    fn capabilities(&self) -> WebViewCapabilities {
        WebViewCapabilities {
            carrier: WebViewCarrier::Texture,
            keyboard: Some(KeyboardCapabilities {
                delivery: KeyboardDelivery::Forwarded,
                named_keys: true,
                committed_text: true,
            }),
            focus: Some(FocusCapabilities {
                reports_page_focus: true,
                engine_handoff: true,
                pointer_lock: true,
            }),
            ime: Some(ImeCapabilities {
                delivery: KeyboardDelivery::Forwarded,
                preedit: true,
                delete_surrounding: true,
                surrounding_text: true,
                purpose_and_hints: true,
                caret_geometry: true,
            }),
            cursor: Some(CursorCapabilities {
                named_shapes: true,
                custom_images: true,
                hidden: true,
            }),
            clipboard: Some(ClipboardCapabilities {
                read_text: true,
                write_text: true,
                read_bytes: false,
                write_bytes: false,
                change_count: true,
            }),
            cookies: Some(CookieCapabilities {
                read: true,
                named_read: true,
                write: true,
                clear: true,
                clear_all: true,
                http_only: true,
            }),
            drag_drop: Some(ui_webview::DragDropCapabilities {
                page_source: true,
                page_target: true,
                custom_image: true,
            }),
            dialogs: Some(DialogCapabilities {
                javascript: true,
                file_chooser: false,
                permissions: true,
            }),
            accessibility: None,
        }
    }

    fn navigate(&self, url: &str) -> Result<(), WebViewError> {
        self.state.navigate(url)
    }

    fn resize(&self, viewport: WebViewViewport) -> Result<(), WebViewError> {
        let viewport = viewport.validate()?;
        self.state.resize(viewport)
    }

    fn set_visible(&self, visible: bool) -> Result<(), WebViewError> {
        self.state.set_visible(visible)
    }

    fn set_focus(&self, focused: bool) -> Result<(), WebViewError> {
        self.state.set_focused(focused)
    }

    fn input(&self, input: WebViewInput) -> Result<(), WebViewError> {
        self.state.input(input)
    }

    fn set_context_menu_mode(&self, mode: WebViewContextMenuMode) -> Result<(), WebViewError> {
        if self.state.closed.get() {
            return Err(WebViewError::Closed);
        }
        let runtime = self.state.runtime()?;
        unsafe {
            ui_webview_wpe_browser_set_context_menu_mode(
                runtime,
                c_int::from(mode == WebViewContextMenuMode::Host),
            );
        }
        Ok(())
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
        self.state.read_cookies(filter)
    }

    fn set_cookie(&self, request: CookieSetRequest) -> Result<WebViewOperationId, WebViewError> {
        self.state.set_cookie(&request)
    }

    fn clear_cookies(
        &self,
        filter: Option<CookieFilter>,
    ) -> Result<WebViewOperationId, WebViewError> {
        self.state.clear_cookies(filter.as_ref())
    }

    fn respond(&self, response: WebViewResponse) -> Result<(), WebViewError> {
        self.state.respond(response)
    }

    fn poll_update(&self, context: &mut Context<'_>) -> Poll<Result<(), WebViewError>> {
        if self.state.frame.borrow().is_some() || !self.state.events.borrow().is_empty() {
            return Poll::Ready(Ok(()));
        }
        if self.state.closed.get() {
            return Poll::Ready(Err(WebViewError::Closed));
        }
        *self.state.waiter.borrow_mut() = Some(context.waker().clone());
        Poll::Pending
    }

    fn take_frame(&self) -> Option<WebViewFrame> {
        self.state.frame.borrow_mut().take()
    }

    fn take_events(&self) -> Vec<WebViewEvent> {
        self.state.events.borrow_mut().drain()
    }

    fn close(&self) {
        self.state.close();
    }
}

struct ViewState {
    id: WebViewId,
    size: Cell<WebViewViewport>,
    runtime: Cell<*mut WpeBrowser>,
    copier: Rc<DmaBufCopier>,
    wake: Arc<dyn HostWaker>,
    frame: RefCell<Option<WebViewFrame>>,
    events: RefCell<WebViewEventQueue>,
    requests: RefCell<PendingWebViewRequests>,
    native_requests: RefCell<FastMap<u64, u64>>,
    operations: RefCell<PendingWebViewOperations>,
    cookie_operations: RefCell<FastMap<u64, CookieOperation>>,
    waiter: RefCell<Option<Waker>>,
    last_frame: RefCell<Option<Arc<ui_gpu_egl::external::DmaBufImage>>>,
    closed: Cell<bool>,
    modifiers: Cell<WebViewModifiers>,
    pointer_locked: Cell<bool>,
}

#[derive(Clone)]
enum CookieOperation {
    Read { name: Option<String> },
    Set,
    Clear,
}

struct NativeResponse {
    accepted: bool,
    text: Option<CString>,
    command: u64,
    paths: Vec<CString>,
}

impl NativeResponse {
    fn from_result(result: &WebViewResponseResult) -> Result<Self, WebViewError> {
        match result {
            WebViewResponseResult::JavascriptDialog(response) => {
                use ui_webview::JavascriptDialogResponse;
                Ok(match response {
                    JavascriptDialogResponse::Accept => Self {
                        accepted: true,
                        text: None,
                        command: 0,
                        paths: Vec::new(),
                    },
                    JavascriptDialogResponse::Cancel => Self {
                        accepted: false,
                        text: None,
                        command: 0,
                        paths: Vec::new(),
                    },
                    JavascriptDialogResponse::Prompt(text) => Self {
                        accepted: true,
                        text: Some(CString::new(text.as_str()).map_err(|_| {
                            WebViewError::Backend(
                                "JavaScript prompt contains an embedded NUL".into(),
                            )
                        })?),
                        command: 0,
                        paths: Vec::new(),
                    },
                    _ => return Err(WebViewError::Unsupported),
                })
            }
            WebViewResponseResult::FileChooser(paths) => {
                let paths = paths.as_deref().unwrap_or_default();
                let paths = paths
                    .iter()
                    .map(|path| {
                        let path = path.to_str().ok_or_else(|| {
                            WebViewError::Backend(
                                "selected file path is not valid UTF-8 for WPE".into(),
                            )
                        })?;
                        CString::new(path).map_err(|_| {
                            WebViewError::Backend(
                                "selected file path contains an embedded NUL".into(),
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Self {
                    accepted: !paths.is_empty(),
                    text: None,
                    command: 0,
                    paths,
                })
            }
            WebViewResponseResult::ContextMenu(selected) => Ok(Self {
                accepted: selected.is_some(),
                text: None,
                command: selected.map_or(0, |id| id.as_u64()),
                paths: Vec::new(),
            }),
            WebViewResponseResult::Permission(accepted) => Ok(Self {
                accepted: *accepted,
                text: None,
                command: 0,
                paths: Vec::new(),
            }),
            WebViewResponseResult::PointerLock(accepted) => Ok(Self {
                accepted: *accepted,
                text: None,
                command: 0,
                paths: Vec::new(),
            }),
            WebViewResponseResult::Drag(effect) => Ok(Self {
                accepted: effect.is_some(),
                text: None,
                command: effect.map_or(0, |effect| match effect {
                    ui_core::DropEffect::Copy => 1,
                    ui_core::DropEffect::Move => 2,
                    ui_core::DropEffect::Link => 3,
                }),
                paths: Vec::new(),
            }),
            _ => Err(WebViewError::Unsupported),
        }
    }
}

impl ViewState {
    fn runtime(&self) -> Result<*mut WpeBrowser, WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        let runtime = self.runtime.get();
        if runtime.is_null() {
            Err(WebViewError::Closed)
        } else {
            Ok(runtime)
        }
    }

    fn navigate(&self, url: &str) -> Result<(), WebViewError> {
        let runtime = self.runtime()?;
        let url = CString::new(url)
            .map_err(|_| WebViewError::Backend("webview URL contains an embedded NUL".into()))?;
        unsafe {
            ui_webview_wpe_browser_navigate(runtime, url.as_ptr());
        }
        Ok(())
    }

    fn resize(&self, viewport: WebViewViewport) -> Result<(), WebViewError> {
        self.size.set(viewport);
        let runtime = self.runtime()?;
        let width = i32::try_from(viewport.width).map_err(|_| WebViewError::InvalidSize)?;
        let height = i32::try_from(viewport.height).map_err(|_| WebViewError::InvalidSize)?;
        unsafe {
            ui_webview_wpe_browser_resize(runtime, width, height, f64::from(viewport.scale));
        }
        Ok(())
    }

    fn set_visible(&self, visible: bool) -> Result<(), WebViewError> {
        let runtime = self.runtime()?;
        unsafe {
            ui_webview_wpe_browser_set_visible(runtime, c_int::from(visible));
        }
        Ok(())
    }

    fn set_focused(&self, focused: bool) -> Result<(), WebViewError> {
        let runtime = self.runtime()?;
        unsafe {
            ui_webview_wpe_browser_set_focus(runtime, c_int::from(focused));
        }
        Ok(())
    }

    fn begin_cookie_operation(
        &self,
        kind: CookieOperation,
    ) -> Result<(WebViewOperationId, *mut WpeBrowser), WebViewError> {
        let runtime = self.runtime()?;
        let operation = self.operations.borrow_mut().issue()?;
        self.cookie_operations
            .borrow_mut()
            .insert(operation.serial, kind);
        Ok((operation, runtime))
    }

    fn reject_cookie_start(&self, operation: WebViewOperationId, reason: &str) -> WebViewError {
        self.cookie_operations
            .borrow_mut()
            .remove(&operation.serial);
        if let Err(error) = self.operations.borrow_mut().complete(operation) {
            eprintln!("discard failed WPE cookie operation: {error}");
        }
        WebViewError::Backend(reason.into())
    }

    fn read_cookies(&self, filter: CookieFilter) -> Result<WebViewOperationId, WebViewError> {
        filter.validate()?;
        let url = CString::new(filter.url.as_str())
            .map_err(|_| WebViewError::Backend("cookie URL contains an embedded NUL".into()))?;
        let (operation, runtime) =
            self.begin_cookie_operation(CookieOperation::Read { name: filter.name })?;
        let started =
            unsafe { ui_webview_wpe_browser_read_cookies(runtime, operation.serial, url.as_ptr()) };
        if started == 0 {
            return Err(self.reject_cookie_start(operation, "WPE could not start the cookie read"));
        }
        Ok(operation)
    }

    fn set_cookie(&self, request: &CookieSetRequest) -> Result<WebViewOperationId, WebViewError> {
        request.validate()?;
        let url = CString::new(request.url.as_str())
            .map_err(|_| WebViewError::Backend("cookie URL contains an embedded NUL".into()))?;
        let name = CString::new(request.cookie.name.as_str())
            .map_err(|_| WebViewError::Backend("cookie name contains an embedded NUL".into()))?;
        let value = CString::new(request.cookie.value.as_str())
            .map_err(|_| WebViewError::Backend("cookie value contains an embedded NUL".into()))?;
        let domain = request
            .cookie
            .domain
            .as_deref()
            .map(CString::new)
            .transpose()
            .map_err(|_| WebViewError::Backend("cookie domain contains an embedded NUL".into()))?;
        let path = request
            .cookie
            .path
            .as_deref()
            .map(CString::new)
            .transpose()
            .map_err(|_| WebViewError::Backend("cookie path contains an embedded NUL".into()))?;
        let same_site = match request.cookie.same_site {
            None => -1,
            Some(CookieSameSite::NoRestriction) => 0,
            Some(CookieSameSite::Lax) => 1,
            Some(CookieSameSite::Strict) => 2,
        };
        let expires = request.cookie.expires.map(unix_seconds).transpose()?;
        let (operation, runtime) = self.begin_cookie_operation(CookieOperation::Set)?;
        let started = unsafe {
            ui_webview_wpe_browser_set_cookie(
                runtime,
                operation.serial,
                url.as_ptr(),
                name.as_ptr(),
                value.as_ptr(),
                domain
                    .as_ref()
                    .map_or(std::ptr::null(), |domain| domain.as_ptr()),
                path.as_ref().map_or(std::ptr::null(), |path| path.as_ptr()),
                c_int::from(request.cookie.secure),
                c_int::from(request.cookie.http_only),
                same_site,
                c_int::from(expires.is_some()),
                expires.unwrap_or_default(),
            )
        };
        if started == 0 {
            return Err(self.reject_cookie_start(operation, "WPE could not start the cookie write"));
        }
        Ok(operation)
    }

    fn clear_cookies(
        &self,
        filter: Option<&CookieFilter>,
    ) -> Result<WebViewOperationId, WebViewError> {
        if let Some(filter) = filter {
            filter.validate()?;
        }
        let url = filter
            .map(|filter| CString::new(filter.url.as_str()))
            .transpose()
            .map_err(|_| WebViewError::Backend("cookie URL contains an embedded NUL".into()))?;
        let name = filter
            .and_then(|filter| filter.name.as_deref())
            .map(CString::new)
            .transpose()
            .map_err(|_| WebViewError::Backend("cookie name contains an embedded NUL".into()))?;
        let (operation, runtime) = self.begin_cookie_operation(CookieOperation::Clear)?;
        let started = unsafe {
            ui_webview_wpe_browser_clear_cookies(
                runtime,
                operation.serial,
                url.as_ref().map_or(std::ptr::null(), |url| url.as_ptr()),
                name.as_ref().map_or(std::ptr::null(), |name| name.as_ptr()),
            )
        };
        if started == 0 {
            return Err(self.reject_cookie_start(operation, "WPE could not start clearing cookies"));
        }
        Ok(operation)
    }

    fn complete_cookie_operation(
        &self,
        operation: WebViewOperationId,
        success: bool,
        error: String,
        cookies: Vec<WebViewCookie>,
    ) {
        if let Err(operation_error) = self.operations.borrow_mut().complete(operation) {
            eprintln!("ignore stale WPE cookie completion: {operation_error}");
            return;
        }
        let kind = self
            .cookie_operations
            .borrow_mut()
            .remove(&operation.serial);
        let result = if success {
            match kind {
                Some(CookieOperation::Read { name }) => {
                    let cookies = cookies
                        .into_iter()
                        .filter(|cookie| name.as_ref().is_none_or(|name| cookie.name == *name))
                        .collect();
                    Ok(WebViewOperationResult::Cookies(cookies))
                }
                Some(CookieOperation::Set) => Ok(WebViewOperationResult::CookieSet),
                Some(CookieOperation::Clear) => Ok(WebViewOperationResult::CookiesCleared),
                None => Err(WebViewError::Unsupported),
            }
        } else {
            Err(WebViewError::Backend(if error.is_empty() {
                "WPE cookie operation failed".into()
            } else {
                error
            }))
        };
        self.event(WebViewEvent::OperationCompleted { operation, result });
    }

    fn fail_cookie_operations(&self, error: WebViewError) {
        let operations = self.operations.borrow_mut().cancel_all();
        self.cookie_operations.borrow_mut().clear();
        for operation in operations {
            self.events
                .borrow_mut()
                .push(WebViewEvent::OperationCompleted {
                    operation,
                    result: Err(error.clone()),
                })
                .unwrap_or_else(|queue_error| {
                    eprintln!("queue WPE cookie cancellation: {queue_error}");
                });
        }
    }

    fn input(&self, input: WebViewInput) -> Result<(), WebViewError> {
        let runtime = self.runtime()?;
        match input {
            WebViewInput::PointerCancelled => {
                unsafe {
                    ui_webview_wpe_browser_pointer_cancel(runtime);
                }
                Ok(())
            }
            WebViewInput::PointerMove {
                x,
                y,
                leave,
                modifiers,
            } => {
                self.apply_modifiers(runtime, modifiers);
                unsafe {
                    ui_webview_wpe_browser_pointer_move(
                        runtime,
                        f64::from(x),
                        f64::from(y),
                        c_int::from(leave),
                    );
                }
                Ok(())
            }
            WebViewInput::PointerMotion {
                delta_x,
                delta_y,
                modifiers,
            } => {
                if !self.pointer_locked.get() {
                    return Err(WebViewError::Unsupported);
                }
                self.apply_modifiers(runtime, modifiers);
                unsafe {
                    ui_webview_wpe_browser_pointer_motion(
                        runtime,
                        f64::from(delta_x),
                        f64::from(delta_y),
                    );
                }
                Ok(())
            }
            WebViewInput::PointerButton {
                x,
                y,
                button,
                pressed,
                clicks,
                modifiers,
            } => {
                self.apply_modifiers(runtime, modifiers);
                let button = match button {
                    WebViewButton::Left => BUTTON_LEFT,
                    WebViewButton::Middle => BUTTON_MIDDLE,
                    WebViewButton::Right => BUTTON_RIGHT,
                };
                unsafe {
                    ui_webview_wpe_browser_pointer_button(
                        runtime,
                        f64::from(x),
                        f64::from(y),
                        button,
                        c_int::from(pressed),
                        c_uint::from(clicks.max(1)),
                    );
                }
                Ok(())
            }
            WebViewInput::Scroll {
                x,
                y,
                delta_x,
                delta_y,
                scroll,
                modifiers,
            } => {
                self.apply_modifiers(runtime, modifiers);
                let time = scroll.time.unwrap_or_default();
                let stop = matches!(scroll.phase_x, ui_core::input::scroll::ScrollPhase::Ended)
                    || matches!(scroll.phase_y, ui_core::input::scroll::ScrollPhase::Ended);
                unsafe {
                    ui_webview_wpe_browser_scroll(
                        runtime,
                        f64::from(x),
                        f64::from(y),
                        f64::from(delta_x),
                        f64::from(delta_y),
                        time,
                        c_int::from(scroll.time.is_some()),
                        scroll_source(scroll.source),
                        scroll_precision(scroll.precision),
                        c_int::from(stop),
                    );
                }
                Ok(())
            }
            WebViewInput::Key {
                key,
                pressed,
                modifiers,
            } => {
                self.apply_modifiers(runtime, modifiers);
                if let ui_core::Key::Char(character) = key {
                    unsafe {
                        ui_webview_wpe_browser_unicode_key(
                            runtime,
                            u32::from(character),
                            c_int::from(pressed),
                        );
                    }
                } else {
                    let keyval = keyval(key)?;
                    unsafe {
                        ui_webview_wpe_browser_key(runtime, keyval, c_int::from(pressed));
                    }
                }
                Ok(())
            }
            // Wayland emits both `Text(" ")` and `Key::Space`; WPE turns the key event
            // into the page's space insertion, so forwarding both inserts twice.
            WebViewInput::Text(text) if text == " " => Ok(()),
            WebViewInput::Text(text) => self.send_text(runtime, &text),
            WebViewInput::Ime(update) => {
                let commit = update
                    .commit
                    .as_deref()
                    .map(CString::new)
                    .transpose()
                    .map_err(|_| {
                        WebViewError::Backend("IME commit contains an embedded NUL".into())
                    })?;
                let preedit = update
                    .preedit
                    .as_ref()
                    .filter(|preedit| !preedit.is_empty())
                    .map(|preedit| {
                        let cursor = previous_char_boundary(&preedit.text, preedit.cursor);
                        CString::new(preedit.text.as_str())
                            .map(|text| (text, cursor))
                            .map_err(|_| {
                                WebViewError::Backend("IME preedit contains an embedded NUL".into())
                            })
                    })
                    .transpose()?;
                let (preedit_text, preedit_cursor) = match preedit.as_ref() {
                    Some((text, cursor)) => (
                        text.as_ptr(),
                        c_uint::try_from(*cursor).map_err(|_| {
                            WebViewError::Backend(
                                "IME preedit cursor exceeds the backend limit".into(),
                            )
                        })?,
                    ),
                    None => (std::ptr::null(), 0),
                };
                let delete = update.delete.unwrap_or_default();
                let delete_before = c_uint::try_from(delete.before).map_err(|_| {
                    WebViewError::Backend("IME deletion length exceeds the backend limit".into())
                })?;
                let delete_after = c_uint::try_from(delete.after).map_err(|_| {
                    WebViewError::Backend("IME deletion length exceeds the backend limit".into())
                })?;
                unsafe {
                    ui_webview_wpe_browser_ime(
                        runtime,
                        commit
                            .as_ref()
                            .map_or(std::ptr::null(), |text| text.as_ptr()),
                        preedit_text,
                        preedit_cursor,
                        c_int::from(preedit.is_some()),
                        delete_before,
                        delete_after,
                    );
                }
                Ok(())
            }
            WebViewInput::Edit(edit) => self.edit(runtime, edit),
            WebViewInput::Paste(text) => {
                let text = CString::new(text).map_err(|_| {
                    WebViewError::Backend("clipboard text contains an embedded NUL".into())
                })?;
                unsafe {
                    ui_webview_wpe_browser_paste_text(runtime, text.as_ptr());
                }
                Ok(())
            }
            WebViewInput::StartDrag(request) => {
                self.request(WebViewRequest::Drag(request), 0);
                Ok(())
            }
            WebViewInput::DragEnter {
                x,
                y,
                types,
                effect,
            } => self.dispatch_drag("enter", x, y, &types, None, effect),
            WebViewInput::DragOver { x, y, effect } => {
                self.dispatch_drag("over", x, y, &[], None, effect)
            }
            WebViewInput::DragLeave => {
                self.dispatch_drag("leave", 0.0, 0.0, &[], None, Default::default())
            }
            WebViewInput::Drop { x, y, data, effect } => {
                self.dispatch_drag("drop", x, y, &[], Some(&data), effect)?;
                if let Some(text) = data.text() {
                    let runtime = self.runtime()?;
                    let text = CString::new(text).map_err(|_| {
                        WebViewError::Backend("drag text contains an embedded NUL".into())
                    })?;
                    unsafe {
                        ui_webview_wpe_browser_paste_text(runtime, text.as_ptr());
                        ui_webview_wpe_browser_paste(runtime);
                    }
                }
                Ok(())
            }
            _ => Err(WebViewError::Unsupported),
        }
    }

    fn dispatch_drag(
        &self,
        phase: &str,
        x: f32,
        y: f32,
        types: &[String],
        data: Option<&ui_core::DragData>,
        effect: ui_core::DropEffect,
    ) -> Result<(), WebViewError> {
        let runtime = self.runtime()?;
        let mut payload = serde_json::json!({
            "phase": phase,
            "x": x,
            "y": y,
            "types": types,
            "effect": drag_effect_name(effect),
        });
        if let Some(data) = data {
            let items: Vec<_> = data
                .items
                .iter()
                .map(|item| {
                    serde_json::json!({
                        "type": item.mime,
                        "data": String::from_utf8_lossy(&item.data),
                    })
                })
                .collect();
            payload["items"] = serde_json::Value::Array(items);
        }
        let script = CString::new(format!(
            "(window.uiWebViewDrag && window.uiWebViewDrag({payload}), true)"
        ))
        .map_err(|_| WebViewError::Backend("drag script contains an embedded NUL".into()))?;
        unsafe {
            ui_webview_wpe_browser_evaluate(
                runtime,
                script.as_ptr(),
                isize::try_from(script.as_bytes().len()).unwrap_or(-1),
            );
        }
        Ok(())
    }

    fn edit(&self, runtime: *mut WpeBrowser, edit: WebViewEdit) -> Result<(), WebViewError> {
        let succeeded = unsafe {
            match edit {
                WebViewEdit::Copy => ui_webview_wpe_browser_copy(runtime),
                WebViewEdit::Cut => ui_webview_wpe_browser_cut(runtime),
                WebViewEdit::Paste => ui_webview_wpe_browser_paste(runtime),
                WebViewEdit::SelectAll => ui_webview_wpe_browser_select_all(runtime),
                WebViewEdit::Undo => ui_webview_wpe_browser_undo(runtime),
                WebViewEdit::Redo => ui_webview_wpe_browser_redo(runtime),
            }
        };
        if succeeded == 0 {
            return Err(WebViewError::Closed);
        }
        Ok(())
    }

    fn send_text(&self, runtime: *mut WpeBrowser, text: &str) -> Result<(), WebViewError> {
        let text = CString::new(text)
            .map_err(|_| WebViewError::Backend("webview text contains an embedded NUL".into()))?;
        unsafe {
            ui_webview_wpe_browser_text(runtime, text.as_ptr());
        }
        Ok(())
    }

    fn apply_modifiers(&self, runtime: *mut WpeBrowser, modifiers: WebViewModifiers) {
        self.modifiers.set(modifiers);
        unsafe {
            ui_webview_wpe_browser_set_modifiers(runtime, modifier_bits(modifiers));
        }
    }

    fn publish_frame(&self, frame: WebViewFrame) {
        if self.closed.get() {
            return;
        }
        *self.frame.borrow_mut() = Some(frame);
        self.notify();
    }

    fn request(&self, body: WebViewRequest, native_handle: u64) {
        if let Err(error) = self.events.borrow().can_accept() {
            self.respond_native(
                native_handle,
                &NativeResponse {
                    accepted: false,
                    text: None,
                    command: 0,
                    paths: Vec::new(),
                },
                matches!(body, WebViewRequest::ContextMenu(_)),
            );
            self.fail(error);
            return;
        }
        let request = match self.requests.borrow_mut().issue(body.clone()) {
            Ok(request) => request,
            Err(error) => {
                self.respond_native(
                    native_handle,
                    &NativeResponse {
                        accepted: false,
                        text: None,
                        command: 0,
                        paths: Vec::new(),
                    },
                    matches!(body, WebViewRequest::ContextMenu(_)),
                );
                self.fail(error);
                return;
            }
        };
        self.native_requests
            .borrow_mut()
            .insert(request.serial, native_handle);
        self.event(WebViewEvent::Requested { request, body });
    }

    fn respond(&self, response: WebViewResponse) -> Result<(), WebViewError> {
        if self.closed.get() {
            return Err(WebViewError::Closed);
        }
        let native = NativeResponse::from_result(&response.result)?;
        if !self
            .native_requests
            .borrow()
            .contains_key(&response.request.serial)
        {
            return Err(WebViewError::Unsupported);
        }
        self.requests.borrow_mut().complete(&response)?;
        let native_handle = self
            .native_requests
            .borrow_mut()
            .remove(&response.request.serial)
            .ok_or(WebViewError::Unsupported)?;
        self.respond_native(
            native_handle,
            &native,
            matches!(response.result, WebViewResponseResult::ContextMenu(_)),
        );
        Ok(())
    }

    fn respond_native(&self, handle: u64, response: &NativeResponse, context_menu: bool) {
        if handle == 0 {
            return;
        }
        let runtime = self.runtime.get();
        if runtime.is_null() {
            return;
        }
        let pointers: Vec<_> = response.paths.iter().map(|path| path.as_ptr()).collect();
        unsafe {
            ui_webview_wpe_browser_respond(
                runtime,
                handle,
                c_int::from(response.accepted),
                response
                    .text
                    .as_ref()
                    .map_or(std::ptr::null(), |text| text.as_ptr()),
                response.command,
                if pointers.is_empty() {
                    std::ptr::null()
                } else {
                    pointers.as_ptr()
                },
                pointers.len(),
                c_int::from(context_menu),
            );
        }
    }

    fn cancel_requests(&self) {
        let runtime = self.runtime.get();
        if !runtime.is_null() {
            unsafe {
                ui_webview_wpe_browser_cancel_requests(runtime);
            }
        }
        self.requests.borrow_mut().cancel_all();
        self.native_requests
            .borrow_mut()
            .retain(|_, handle| *handle != 0);
    }

    fn event(&self, event: WebViewEvent) {
        if self.closed.get() && !matches!(event, WebViewEvent::Closed) {
            return;
        }
        if let Err(error) = self.events.borrow_mut().push(event) {
            self.fail(error);
        }
        self.notify();
    }

    fn fail(&self, error: WebViewError) {
        if self.closed.replace(true) {
            return;
        }
        self.pointer_locked.set(false);
        self.frame.borrow_mut().take();
        self.cancel_requests();
        self.fail_cookie_operations(error.clone());
        self.events.borrow_mut().fail(error);
        self.notify();
    }

    fn notify(&self) {
        self.wake.wake();
        if let Some(waiter) = self.waiter.borrow_mut().take() {
            waiter.wake();
        }
    }

    fn close(&self) {
        self.cancel_requests();
        self.mark_closed();
        self.release_runtime();
    }

    fn mark_closed(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.frame.borrow_mut().take();
        self.last_frame.borrow_mut().take();
        self.cancel_requests();
        self.fail_cookie_operations(WebViewError::Closed);
        self.events.borrow_mut().close();
        self.notify();
    }

    fn release_runtime(&self) {
        let runtime = self.runtime.replace(std::ptr::null_mut());
        if !runtime.is_null() {
            unsafe {
                ui_webview_wpe_browser_close(runtime);
                ui_webview_wpe_browser_free(runtime);
            }
        }
    }
}

impl Drop for ViewState {
    fn drop(&mut self) {
        let runtime = self.runtime.replace(std::ptr::null_mut());
        if !runtime.is_null() {
            unsafe {
                ui_webview_wpe_browser_close(runtime);
                ui_webview_wpe_browser_free(runtime);
            }
        }
    }
}

struct WpeSurface(Arc<ui_gpu_egl::external::DmaBufImage>);

impl WebViewSurface for WpeSurface {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn image(&self, image_id: u64) -> Option<ImageEntry> {
        let external: Arc<dyn ui_core::render::draw::ExternalImage> = self.0.clone();
        Some(ImageEntry {
            id: image_id,
            width: self.0.width,
            height: self.0.height,
            source: ImageSource::External(external),
            colour: ui_core::foundation::colour::ContentColour::SDR,
            sampling: Sampling::Smooth,
        })
    }
}

unsafe extern "C" fn frame_rendered(
    owner: *mut c_void,
    width: c_int,
    height: c_int,
    format: u32,
    plane_count: u32,
    file_descriptor: c_int,
    offset: u32,
    stride: u32,
    modifier: u64,
) {
    let Some(state) = (unsafe { state_from_owner(owner) }) else {
        return;
    };
    if plane_count != 1 || width <= 0 || height <= 0 || file_descriptor < 0 {
        state.event(WebViewEvent::ProcessFailed(
            "WPE produced an unsupported dma-buf frame".into(),
        ));
        return;
    }
    let Some(width) = u32::try_from(width).ok() else {
        state.event(WebViewEvent::ProcessFailed(
            "WPE frame width is invalid".into(),
        ));
        return;
    };
    let Some(height) = u32::try_from(height).ok() else {
        state.event(WebViewEvent::ProcessFailed(
            "WPE frame height is invalid".into(),
        ));
        return;
    };
    let description = DmaBufDesc {
        fd: file_descriptor,
        width,
        height,
        stride,
        offset,
        format,
        modifier,
    };
    match state.copier.copy(&description) {
        Ok(image) => {
            *state.last_frame.borrow_mut() = Some(Arc::clone(&image));
            state.publish_frame(WebViewFrame::Texture(Rc::new(WpeSurface(image))))
        }
        Err(error) => state.event(WebViewEvent::ProcessFailed(format!(
            "WPE dma-buf copy failed: {error}"
        ))),
    }
}

unsafe extern "C" fn loading_changed(owner: *mut c_void, loading: c_int) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.event(WebViewEvent::Loading(loading != 0));
    }
}

unsafe extern "C" fn load_failed(owner: *mut c_void, uri: *const c_char, reason: *const c_char) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.event(WebViewEvent::LoadFailed {
            url: unsafe { string(uri) },
            reason: unsafe { string(reason) },
        });
    }
}

unsafe extern "C" fn process_failed(owner: *mut c_void, reason: *const c_char) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.event(WebViewEvent::ProcessFailed(unsafe { string(reason) }));
    }
}

unsafe extern "C" fn popup_requested(
    owner: *mut c_void,
    uri: *const c_char,
    target_frame_name: *const c_char,
    user_gesture: c_int,
) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.event(WebViewEvent::PopupRequested(PopupRequest {
            url: unsafe { string(uri) },
            target_frame_name: unsafe { string(target_frame_name) },
            disposition: PopupDisposition::NewWindow,
            user_gesture: user_gesture != 0,
        }));
    }
}

unsafe extern "C" fn page_focus_changed(owner: *mut c_void, focused: c_int) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.event(WebViewEvent::PageFocusChanged {
            focused: focused != 0,
        });
    }
}

unsafe extern "C" fn ime_caret_changed(
    owner: *mut c_void,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        let rect = (width > 0 && height > 0).then_some(WebViewRect {
            x: x as f32,
            y: y as f32,
            width: width as f32,
            height: height as f32,
        });
        state.event(WebViewEvent::ImeCaretChanged { rect });
    }
}

unsafe extern "C" fn ime_purpose_changed(owner: *mut c_void, purpose: c_int) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        use ui_core::input::ime::ContentPurpose;
        let purpose = match purpose {
            1 => ContentPurpose::Number,
            2 => ContentPurpose::Digits,
            3 => ContentPurpose::Phone,
            4 => ContentPurpose::Url,
            5 => ContentPurpose::Email,
            6 => ContentPurpose::Password,
            7 => ContentPurpose::Search,
            _ => ContentPurpose::Normal,
        };
        state.event(WebViewEvent::ImePurposeChanged { purpose });
    }
}

unsafe extern "C" fn ime_surrounding_changed(
    owner: *mut c_void,
    text: *const c_char,
    cursor: c_uint,
    anchor: c_uint,
) {
    let Some(state) = (unsafe { state_from_owner(owner) }) else {
        return;
    };
    let surrounding = if text.is_null() {
        None
    } else {
        let text = unsafe { string(text) };
        let cursor = clamp_char_boundary(&text, cursor as usize);
        let anchor = clamp_char_boundary(&text, anchor as usize);
        Some((text, cursor, anchor))
    };
    state.event(WebViewEvent::ImeSurroundingChanged { surrounding });
}

unsafe extern "C" fn cursor_named(owner: *mut c_void, name: *const c_char) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        let cursor = WebViewCursor::Shape(cursor_shape_from_name(unsafe { string(name) }.as_str()));
        state.event(WebViewEvent::PageCursorChanged { cursor });
    }
}

unsafe extern "C" fn cursor_custom(
    owner: *mut c_void,
    pixels: *const u8,
    size: usize,
    width: c_uint,
    height: c_uint,
    stride: c_uint,
    hotspot_x: c_uint,
    hotspot_y: c_uint,
) {
    let Some(state) = (unsafe { state_from_owner(owner) }) else {
        return;
    };
    let pixels = if pixels.is_null() || size == 0 {
        &[][..]
    } else {
        // SAFETY: WPE owns the GBytes for the duration of this class callback.
        unsafe { std::slice::from_raw_parts(pixels, size) }
    };
    let cursor = WebViewCursorImage::from_premultiplied_bgra(
        width,
        height,
        hotspot_x,
        hotspot_y,
        state.size.get().scale,
        stride as usize,
        pixels,
    )
    .map(WebViewCursor::Custom)
    .unwrap_or_else(|error| {
        log::warn!("invalid WPE custom cursor: {error}");
        WebViewCursor::Shape(ui_core::CursorShape::Arrow)
    });
    state.event(WebViewEvent::PageCursorChanged { cursor });
}

unsafe extern "C" fn cursor_hidden(owner: *mut c_void) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.event(WebViewEvent::PageCursorChanged {
            cursor: WebViewCursor::Hidden,
        });
    }
}

fn cursor_shape_from_name(name: &str) -> ui_core::CursorShape {
    use ui_core::CursorShape;
    match name {
        "text" => CursorShape::Text,
        "crosshair" => CursorShape::Crosshair,
        "pointer" => CursorShape::PointingHand,
        "grab" => CursorShape::Grab,
        "grabbing" => CursorShape::Grabbing,
        "move" | "all-scroll" => CursorShape::Move,
        "not-allowed" => CursorShape::NotAllowed,
        "copy" => CursorShape::Copy,
        "alias" => CursorShape::Alias,
        "no-drop" => CursorShape::NoDrop,
        "e-resize" | "ew-resize" => CursorShape::ResizeHorizontal,
        "n-resize" | "s-resize" | "ns-resize" => CursorShape::ResizeVertical,
        "nw-resize" | "se-resize" | "nwse-resize" => CursorShape::ResizeDiagonalDownRight,
        "ne-resize" | "sw-resize" | "nesw-resize" => CursorShape::ResizeDiagonalUpRight,
        "col-resize" => CursorShape::ResizeColumn,
        "row-resize" => CursorShape::ResizeRow,
        "zoom-in" => CursorShape::ZoomIn,
        "zoom-out" => CursorShape::ZoomOut,
        _ => CursorShape::Arrow,
    }
}

unsafe extern "C" fn clipboard_write(owner: *mut c_void, text: *const c_char) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        let text = unsafe { string(text) };
        if !text.is_empty() {
            state.event(WebViewEvent::ClipboardWrite(
                ui_core::input::clipboard::ClipboardContent::Text(text),
            ));
        }
    }
}

unsafe extern "C" fn context_menu(
    owner: *mut c_void,
    handle: u64,
    x: c_int,
    y: c_int,
    items: *const WpeContextMenuItem,
    item_count: usize,
) {
    let Some(state) = (unsafe { state_from_owner(owner) }) else {
        return;
    };
    let entries = if items.is_null() || item_count == 0 {
        &[][..]
    } else {
        // SAFETY: the shim owns the array for the duration of this callback.
        unsafe { std::slice::from_raw_parts(items, item_count) }
    };
    state.request(
        WebViewRequest::ContextMenu(ContextMenuRequest {
            view: state.id,
            position: Point::new(x as f32 + state.size.get().x, y as f32 + state.size.get().y),
            items: nested_context_menu(entries, 0),
        }),
        handle,
    );
}

fn nested_context_menu(entries: &[WpeContextMenuItem], parent: u64) -> Vec<MenuItem> {
    entries
        .iter()
        .filter(|entry| entry.parent == parent)
        .map(|entry| {
            let id = Id::from_u64(entry.id);
            let label = unsafe { string(entry.label) };
            let mut item = match entry.kind {
                1 => MenuItem::separator(),
                2 => MenuItem::submenu(id, label, nested_context_menu(entries, entry.id)),
                _ => MenuItem::new(id, label),
            };
            item.enabled = entry.enabled != 0;
            item.checked = entry.checked != 0;
            item
        })
        .collect()
}

unsafe extern "C" fn requested(
    owner: *mut c_void,
    handle: u64,
    kind: c_int,
    mode: c_int,
    primary: *const c_char,
    secondary: *const c_char,
    origin: *const c_char,
    values: *const *const c_char,
    value_count: usize,
) {
    DRAG_FRAME_STATE.with(|state| state.set(owner.cast::<ViewState>()));
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DRAG_FRAME_STATE.with(|state| state.set(std::ptr::null()));
        }
    }
    let _reset = Reset;
    let Some(state) = (unsafe { state_from_owner(owner) }) else {
        return;
    };
    let values = if values.is_null() || value_count == 0 {
        Vec::new()
    } else {
        // SAFETY: the shim passes a callback-scoped array with `value_count` entries.
        unsafe { std::slice::from_raw_parts(values, value_count) }
            .iter()
            .map(|value| unsafe { string(*value) })
            .collect()
    };
    let body = match kind {
        1 => {
            use ui_webview::JavascriptDialogKind;
            let kind = match mode {
                1 => JavascriptDialogKind::Confirm,
                2 => JavascriptDialogKind::Prompt,
                3 => JavascriptDialogKind::BeforeUnload,
                _ => JavascriptDialogKind::Alert,
            };
            WebViewRequest::Dialog(ui_webview::DialogRequest::Javascript(
                ui_webview::JavascriptDialogRequest {
                    kind,
                    message: unsafe { string(primary) },
                    default_prompt: unsafe { string(secondary) },
                    origin_url: unsafe { string(origin) },
                },
            ))
        }
        2 => WebViewRequest::Dialog(ui_webview::DialogRequest::FileChooser(
            ui_webview::FileChooserRequest {
                mode: if mode != 0 {
                    ui_webview::FileChooserMode::OpenMultiple
                } else {
                    ui_webview::FileChooserMode::Open
                },
                title: String::new(),
                default_file_name: String::new(),
                accept_types: values,
            },
        )),
        3 => WebViewRequest::Dialog(ui_webview::DialogRequest::Permission(
            ui_webview::PermissionRequest {
                origin_url: unsafe { string(origin) },
                permissions: values,
            },
        )),
        4 => WebViewRequest::PointerLock(ui_webview::PointerLockRequest {
            origin_url: unsafe { string(origin) },
        }),
        6 => {
            let Some(drag) = parse_drag_message(&unsafe { string(primary) }) else {
                if let Ok(runtime) = state.runtime() {
                    unsafe {
                        ui_webview_wpe_browser_respond(
                            runtime,
                            handle,
                            0,
                            std::ptr::null(),
                            0,
                            std::ptr::null(),
                            0,
                            0,
                        );
                    }
                }
                return;
            };
            WebViewRequest::Drag(drag)
        }
        _ => {
            if let Ok(runtime) = state.runtime() {
                unsafe {
                    ui_webview_wpe_browser_respond(
                        runtime,
                        handle,
                        0,
                        std::ptr::null(),
                        0,
                        std::ptr::null(),
                        0,
                        0,
                    );
                }
            }
            return;
        }
    };
    state.request(body, handle);
}

fn parse_drag_message(json: &str) -> Option<ui_webview::DragRequest> {
    use ui_core::input::dnd::{DragData, DragItem, DropEffect, DropEffects};
    use ui_webview::DragRequest;

    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let x = value.get("x")?.as_f64()? as f32;
    let y = value.get("y")?.as_f64()? as f32;
    let mut items = Vec::new();
    for item in value.get("items")?.as_array()? {
        let mime = item.get("type")?.as_str()?.to_owned();
        let data = item.get("data")?.as_str()?.as_bytes().to_vec();
        if !mime.is_empty() && !data.is_empty() {
            items.push(DragItem { mime, data });
        }
    }
    if items.is_empty() {
        return None;
    }
    let (effects, preferred) = match value.get("effect").and_then(|effect| effect.as_str()) {
        Some("move") => (DropEffects::MOVE, DropEffect::Move),
        Some("link") => (DropEffects::LINK, DropEffect::Link),
        Some("all") | Some("copyMove") | Some("copyLink") | Some("linkMove") => {
            (DropEffects::ALL, DropEffect::Copy)
        }
        _ => (DropEffects::COPY, DropEffect::Copy),
    };
    let mut rect = None;
    if let Some(frame_rect) = value.get("rect") {
        if let (Some(left), Some(top), Some(width), Some(height)) = (
            frame_rect.get("x").and_then(serde_json::Value::as_f64),
            frame_rect.get("y").and_then(serde_json::Value::as_f64),
            frame_rect.get("width").and_then(serde_json::Value::as_f64),
            frame_rect.get("height").and_then(serde_json::Value::as_f64),
        ) {
            let (width, height) = (width as f32, height as f32);
            if width > 0.0 && height > 0.0 && width <= 1024.0 && height <= 1024.0 {
                rect = Some(ui_core::Rect::new(left as f32, top as f32, width, height));
            }
        }
    }
    let image = rect.and_then(|rect| drag_image_from_frame(rect, Point::new(x, y)));
    Some(DragRequest {
        data: DragData::new(items).with_effects(effects, preferred),
        origin: Point::new(x, y),
        image,
    })
}

fn drag_effect_name(effect: ui_core::DropEffect) -> &'static str {
    match effect {
        ui_core::DropEffect::Copy => "copy",
        ui_core::DropEffect::Move => "move",
        ui_core::DropEffect::Link => "link",
    }
}

fn drag_image_from_frame(
    rect: ui_core::Rect,
    origin: Point,
) -> Option<ui_webview::WebViewDragImage> {
    let state = DRAG_FRAME_STATE.with(|state| state.get());
    if state.is_null() {
        return None;
    }
    let state = unsafe { &*state };
    let image = state.last_frame.borrow().as_ref().cloned()?;
    let pixels = state.copier.read_pixels(&image).ok()?;
    let scale = state.size.get().scale;
    let crop = ui_webview::WebViewDragImage::from_frame(
        image.width,
        image.height,
        &pixels,
        rect,
        origin,
        scale,
    )
    .ok()??;
    Some(ui_webview::WebViewDragImage {
        width: crop.width,
        height: crop.height,
        hotspot_x: crop.hotspot_x,
        hotspot_y: crop.hotspot_y,
        scale: crop.scale,
        rgba: crop.rgba,
    })
}

thread_local! {
    static DRAG_FRAME_STATE: Cell<*const ViewState> = const { Cell::new(std::ptr::null()) };
}

unsafe extern "C" fn closed(owner: *mut c_void) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.cancel_requests();
        state.mark_closed();
    }
}

unsafe extern "C" fn pointer_lock_changed(owner: *mut c_void, locked: c_int) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        let locked = locked != 0;
        state.pointer_locked.set(locked);
        state.event(WebViewEvent::PointerLockChanged { locked });
    }
}

unsafe extern "C" fn focus_move_requested(owner: *mut c_void, next: c_int) {
    if let Some(state) = unsafe { state_from_owner(owner) } {
        state.event(WebViewEvent::FocusMoveRequested { next: next != 0 });
    }
}

unsafe extern "C" fn cookie_completed(
    owner: *mut c_void,
    serial: u64,
    success: c_int,
    error: *const c_char,
    cookies: *const WpeCookie,
    cookie_count: usize,
) {
    let Some(state) = (unsafe { state_from_owner(owner) }) else {
        return;
    };
    let cookies = if success == 0 || cookies.is_null() {
        Vec::new()
    } else {
        // SAFETY: the shim passes a callback-scoped array with `cookie_count` entries.
        unsafe { std::slice::from_raw_parts(cookies, cookie_count) }
            .iter()
            .map(|cookie| WebViewCookie {
                name: unsafe { string(cookie.name) },
                value: unsafe { string(cookie.value) },
                domain: nonempty(unsafe { string(cookie.domain) }),
                path: nonempty(unsafe { string(cookie.path) }),
                secure: cookie.secure != 0,
                http_only: cookie.http_only != 0,
                same_site: match cookie.same_site {
                    0 => Some(CookieSameSite::NoRestriction),
                    1 => Some(CookieSameSite::Lax),
                    2 => Some(CookieSameSite::Strict),
                    _ => None,
                },
                expires: (cookie.has_expires != 0)
                    .then(|| system_time(cookie.expires))
                    .flatten(),
            })
            .collect()
    };
    state.complete_cookie_operation(
        WebViewOperationId {
            view: state.id,
            serial,
        },
        success != 0,
        unsafe { string(error) },
        cookies,
    );
}

unsafe fn state_from_owner<'a>(owner: *mut c_void) -> Option<&'a ViewState> {
    if owner.is_null() {
        None
    } else {
        Some(unsafe { &*owner.cast::<ViewState>() })
    }
}

unsafe fn string(value: *const c_char) -> String {
    if value.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned()
    }
}

fn nonempty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn system_time(seconds: i64) -> Option<SystemTime> {
    let duration = Duration::from_secs(seconds.unsigned_abs());
    if seconds >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(duration)
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(duration)
    }
}

fn unix_seconds(time: SystemTime) -> Result<i64, WebViewError> {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs())
            .map_err(|_| WebViewError::Backend("cookie expiration is out of range".into())),
        Err(_) => Err(WebViewError::Backend(
            "cookie expiration predates the Unix epoch".into(),
        )),
    }
}

fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn previous_char_boundary(text: &str, offset: usize) -> usize {
    clamp_char_boundary(text, offset)
}

fn take_error(error: *mut c_char) -> String {
    if error.is_null() {
        "WPE reported an unknown error".into()
    } else {
        let message = unsafe { string(error) };
        unsafe {
            ui_webview_wpe_free(error);
        }
        message
    }
}

fn scroll_source(source: ui_core::input::scroll::ScrollSource) -> c_uint {
    use ui_core::input::scroll::ScrollSource;
    match source {
        ScrollSource::Unknown => SCROLL_SOURCE_UNKNOWN,
        ScrollSource::Wheel => SCROLL_SOURCE_WHEEL,
        ScrollSource::WheelTilt => SCROLL_SOURCE_WHEEL_TILT,
        ScrollSource::Finger => SCROLL_SOURCE_FINGER,
        ScrollSource::Continuous => SCROLL_SOURCE_CONTINUOUS,
    }
}

fn scroll_precision(precision: ui_core::input::scroll::ScrollPrecision) -> c_uint {
    use ui_core::input::scroll::ScrollPrecision;
    match precision {
        ScrollPrecision::Unknown => SCROLL_PRECISION_UNKNOWN,
        ScrollPrecision::Discrete => SCROLL_PRECISION_DISCRETE,
        ScrollPrecision::Precise => SCROLL_PRECISION_PRECISE,
    }
}

fn modifier_bits(modifiers: WebViewModifiers) -> u32 {
    (u32::from(modifiers.shift) * MODIFIER_SHIFT)
        | (u32::from(modifiers.control) * MODIFIER_CONTROL)
        | (u32::from(modifiers.alt) * MODIFIER_ALT)
        | (u32::from(modifiers.meta) * MODIFIER_META)
        | (u32::from(modifiers.left_button) * MODIFIER_POINTER_LEFT)
        | (u32::from(modifiers.middle_button) * MODIFIER_POINTER_MIDDLE)
        | (u32::from(modifiers.right_button) * MODIFIER_POINTER_RIGHT)
}

fn keyval(key: ui_core::Key) -> Result<u32, WebViewError> {
    use ui_core::Key;
    Ok(match key {
        Key::Escape => 0xff1b,
        Key::Enter => 0xff0d,
        Key::Space => 0x20,
        Key::Tab => 0xff09,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Insert => 0xff63,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::Left => 0xff51,
        Key::Right => 0xff53,
        Key::Up => 0xff52,
        Key::Down => 0xff54,
        Key::Print => 0xff61,
        Key::Menu => 0xff67,
        Key::Function(number @ 1..=24) => 0xffbd + u32::from(number),
        Key::Function(_) => return Err(WebViewError::Unsupported),
        Key::Char(character) => u32::from(character),
    })
}
