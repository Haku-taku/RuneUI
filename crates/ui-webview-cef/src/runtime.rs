use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cef::*;
use ui_core::Waker;
use ui_core::foundation::collections::FastMap;
use ui_webview::*;

static INITIALIZED: AtomicBool = AtomicBool::new(false);
const SERVICE_INTERVAL: Duration = Duration::from_millis(30);
const PAGE_FOCUS_MESSAGE: &str = "ui-webview-page-focus";
const PAGE_POINTER_LOCK_MESSAGE: &str = "ui-webview-page-pointer-lock";
const PAGE_POINTER_LOCK_CALLBACK: &str = "__uiWebViewPointerLockChanged";
const PAGE_POINTER_LOCK_SCRIPT: &str = "(function () {\
    const notify = window.__uiWebViewPointerLockChanged;\
    if (typeof notify !== 'function' || window.__uiWebViewPointerLockObserved) return;\
    Object.defineProperty(window, '__uiWebViewPointerLockObserved', { value: true });\
    try { delete window.__uiWebViewPointerLockChanged; } catch (_) {}\
    const update = () => notify(document.pointerLockElement !== null);\
    document.addEventListener('pointerlockchange', update, true);\
    document.addEventListener('pointerlockerror', update, true);\
    update();\
})();";
const PIXELS_PER_SCROLL_TICK: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CefRendering {
    Automatic,
    Software,
    Gpu,
}

/// Runtime files must match the pinned cef crate. The application executable is
/// the default subprocess helper, so applications never package a framework binary.
pub struct CefOptions {
    pub rendering: CefRendering,
    pub library: PathBuf,
    pub helper: PathBuf,
    pub resources: PathBuf,
    pub locales: PathBuf,
    pub cache: PathBuf,
}

impl CefOptions {
    pub fn discover() -> Result<Self, WebViewError> {
        let executable = std::env::current_exe()
            .map_err(|error| WebViewError::Unavailable(error.to_string()))?;
        let assets = crate::assets::RuntimeAssets::discover()
            .map_err(|error| WebViewError::Unavailable(error.to_string()))?;
        let helper = std::env::var_os("UI_WEBVIEW_CEF_HELPER")
            .map(PathBuf::from)
            .unwrap_or_else(|| executable.clone());
        let library = std::env::var_os("UI_WEBVIEW_CEF_LIBRARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| assets.library().to_path_buf());
        let cache = match std::env::var_os("UI_WEBVIEW_CEF_CACHE") {
            Some(cache) => PathBuf::from(cache),
            None => std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
                .ok_or_else(|| {
                    WebViewError::Unavailable("CEF needs an absolute cache directory".into())
                })?
                .join("ui/webview-cef")
                .join(
                    executable.file_stem().ok_or_else(|| {
                        WebViewError::Unavailable("executable has no name".into())
                    })?,
                ),
        };
        Ok(Self {
            rendering: match std::env::var("UI_WEBVIEW_CEF_RENDERING").as_deref() {
                Ok("software") => CefRendering::Software,
                Ok("gpu") => CefRendering::Gpu,
                Ok("auto") | Err(std::env::VarError::NotPresent) => CefRendering::Automatic,
                _ => {
                    return Err(WebViewError::Unavailable(
                        "UI_WEBVIEW_CEF_RENDERING must be auto, gpu or software".into(),
                    ));
                }
            },
            library,
            locales: assets.locales().to_path_buf(),
            resources: assets.root().to_path_buf(),
            helper,
            cache,
        })
    }
}

struct Arguments {
    _strings: Vec<CString>,
    _pointers: Vec<*mut std::ffi::c_char>,
    main: MainArgs,
}

impl Arguments {
    fn new() -> Result<Self, WebViewError> {
        use std::os::unix::ffi::OsStrExt;
        let strings = std::env::args_os()
            .map(|argument| CString::new(argument.as_bytes()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| WebViewError::Backend(error.to_string()))?;
        let pointers: Vec<_> = strings
            .iter()
            .map(|value| value.as_ptr().cast_mut())
            .collect();
        let main = MainArgs {
            argc: i32::try_from(pointers.len())
                .map_err(|error| WebViewError::Backend(error.to_string()))?,
            argv: pointers.as_ptr().cast_mut(),
        };
        Ok(Self {
            _strings: strings,
            _pointers: pointers,
            main,
        })
    }
}

pub fn execute_subprocess() -> Result<i32, WebViewError> {
    const LIBRARY_SWITCH: &str = "--ui-webview-cef-library=";
    let library = std::env::args_os()
        .find_map(|argument| {
            argument
                .to_str()?
                .strip_prefix(LIBRARY_SWITCH)
                .map(PathBuf::from)
        })
        .ok_or_else(|| {
            WebViewError::Unavailable("CEF helper needs a library path from its host".into())
        })?;
    load_runtime(&library)?;
    let arguments = Arguments::new()?;
    let code = cef::execute_process(Some(&arguments.main), None, std::ptr::null_mut());
    if code < 0 {
        return Err(WebViewError::Backend(
            "CEF helper was invoked without a subprocess type".into(),
        ));
    }
    Ok(code)
}

pub fn execute_subprocess_if_requested() -> Result<Option<i32>, WebViewError> {
    let requested = std::env::args_os().any(|argument| {
        argument
            .to_str()
            .is_some_and(|argument| argument == "--type" || argument.starts_with("--type="))
    });
    requested.then(execute_subprocess).transpose()
}

fn load_runtime(library: &std::path::Path) -> Result<&'static std::path::Path, WebViewError> {
    // SAFETY: the application supplies its trusted CEF distribution; the loader checks ABI before use.
    unsafe { cef_dll_sys::runtime_loading::load_library(library) }
        .map_err(|error| WebViewError::Unavailable(format!("{}: {error}", library.display())))
}

struct Schedule {
    deadline: Mutex<Option<Instant>>,
    wake: Arc<dyn Waker>,
}

wrap_browser_process_handler! {
    struct ProcessHandler { schedule: Arc<Schedule>, library: String }
    impl BrowserProcessHandler {
        fn on_before_child_process_launch(&self, command_line: Option<&mut CommandLine>) {
            if let Some(command_line) = command_line {
                command_line.append_switch_with_value(Some(&"ui-webview-cef-library".into()), Some(&self.library.as_str().into()));
            }
        }
        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            let at = Instant::now().checked_add(Duration::from_millis(delay_ms.max(0) as u64))
                .unwrap_or_else(Instant::now);
            match self.schedule.deadline.lock() {
                Ok(mut deadline) => *deadline = Some(deadline.map_or(at, |old| old.min(at))),
                Err(error) => eprintln!("CEF schedule lock: {error}"),
            }
            self.schedule.wake.wake();
        }
    }
}

wrap_render_process_handler! {
    struct PageFocusProcessHandler;
    impl RenderProcessHandler {
        fn on_context_created(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            let Some(frame) = frame else { return; };
            let Some(context) = context else { return; };
            if frame.is_main() == 0 {
                return;
            }
            let mut handler = PointerLockV8Handler::new(frame.clone());
            let Some(mut callback) = v8_value_create_function(
                Some(&PAGE_POINTER_LOCK_CALLBACK.into()),
                Some(&mut handler),
            ) else {
                eprintln!("CEF could not create the pointer-lock callback");
                return;
            };
            let Some(global) = context.global() else { return; };
            if global.set_value_bykey(
                Some(&PAGE_POINTER_LOCK_CALLBACK.into()),
                Some(&mut callback),
                V8Propertyattribute::default(),
            ) == 0
            {
                eprintln!("CEF could not install the pointer-lock callback");
                return;
            }
            frame.execute_java_script(Some(&PAGE_POINTER_LOCK_SCRIPT.into()), None, 0);
        }
        fn on_focused_node_changed(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            node: Option<&mut Domnode>,
        ) {
            let Some(frame) = frame else { return; };
            let focused = node.is_some_and(|node| node.is_editable() != 0);
            let Some(mut message) =
                process_message_create(Some(&PAGE_FOCUS_MESSAGE.into()))
            else {
                return;
            };
            if let Some(arguments) = message.argument_list() {
                arguments.set_bool(0, i32::from(focused));
            }
            frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
        }
    }
}

wrap_v8_handler! {
    struct PointerLockV8Handler {
        frame: Frame,
    }
    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            exception: Option<&mut CefString>,
        ) -> i32 {
            let locked = arguments
                .and_then(|arguments| arguments.first())
                .and_then(Option::as_ref)
                .filter(|value| value.is_bool() != 0)
                .map(|value| value.bool_value() != 0);
            let Some(locked) = locked else {
                if let Some(exception) = exception {
                    *exception = CefString::from("pointer-lock state must be a boolean");
                }
                return 1;
            };
            let Some(mut message) =
                process_message_create(Some(&PAGE_POINTER_LOCK_MESSAGE.into()))
            else {
                if let Some(exception) = exception {
                    *exception = CefString::from("could not allocate pointer-lock message");
                }
                return 1;
            };
            let Some(arguments) = message.argument_list() else {
                if let Some(exception) = exception {
                    *exception = CefString::from("could not access pointer-lock arguments");
                }
                return 1;
            };
            arguments.set_bool(0, i32::from(locked));
            self.frame
                .send_process_message(ProcessId::BROWSER, Some(&mut message));
            1
        }
    }
}

wrap_app! {
    struct BrowserApp {
        process: BrowserProcessHandler,
        page_focus: RenderProcessHandler,
        render_node: Option<String>,
    }
    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(self.process.clone())
        }
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(self.page_focus.clone())
        }
        fn on_before_command_line_processing(&self, _process_type: Option<&CefString>, command_line: Option<&mut CommandLine>) {
            if let Some(command_line) = command_line {
                command_line.append_switch_with_value(Some(&"ozone-platform".into()), Some(&if self.render_node.is_some() { "wayland" } else { "headless" }.into()));
                command_line.append_switch_with_value(Some(&"force-color-profile".into()), Some(&"srgb".into()));
                if let Some(render_node) = &self.render_node {
                    command_line.append_switch_with_value(Some(&"use-angle".into()), Some(&"gl-egl".into()));
                    command_line.append_switch_with_value(Some(&"render-node-override".into()), Some(&render_node.as_str().into()));
                    command_line.append_switch_with_value(Some(&"disable-features".into()), Some(&"Vulkan".into()));
                } else {
                    command_line.append_switch(Some(&"disable-gpu".into()));
                }
            }
        }
    }
}

struct ViewState {
    id: WebViewId,
    viewport: Cell<WebViewViewport>,
    browser: RefCell<Option<Browser>>,
    closing: Cell<bool>,
    closed: Cell<bool>,
    pixels: RefCell<Option<WebViewFrame>>,
    copier: Option<Rc<ui_gpu_egl::external::DmaBufCopier>>,
    events: RefCell<WebViewEventQueue>,
    requests: RefCell<PendingWebViewRequests>,
    request_callbacks: RefCell<FastMap<u64, NativeRequest>>,
    operations: RefCell<PendingWebViewOperations>,
    cookie_operations: RefCell<FastMap<u64, CookieOperation>>,
    waiter: RefCell<Option<std::task::Waker>>,
    page_focused: Cell<bool>,
    native_focused: Cell<bool>,
    pointer_locked: Cell<bool>,
    selection_text: RefCell<String>,
}

#[derive(Clone, Copy)]
enum CookieOperation {
    Read,
    Set,
    Clear,
}

struct CookieRead {
    cookies: RefCell<Vec<WebViewCookie>>,
    error: RefCell<Option<String>>,
}

struct CookieClear {
    state: Rc<ViewState>,
    operation: WebViewOperationId,
    url: Option<String>,
    remaining: std::cell::Cell<usize>,
    error: RefCell<Option<String>>,
}

#[derive(Clone)]
enum NativeRequest {
    Javascript(JsdialogCallback),
    FileChooser(FileDialogCallback),
    Permission(PermissionPromptCallback),
    MediaPermission {
        callback: MediaAccessCallback,
        requested: u32,
    },
    DragSource {
        host: BrowserHost,
        x: i32,
        y: i32,
    },
}

impl ViewState {
    fn input_scale(&self) -> f32 {
        if self.copier.is_some() {
            self.viewport.get().scale
        } else {
            1.0
        }
    }

    fn view_extent(&self) -> (i32, i32) {
        let viewport = self.viewport.get();
        let scale = f64::from(self.input_scale());
        (
            (f64::from(viewport.width) * scale).ceil() as i32,
            (f64::from(viewport.height) * scale).ceil() as i32,
        )
    }

    fn apply_scale(&self) {
        if self.copier.is_some()
            && let Some(host) = self
                .browser
                .borrow()
                .as_ref()
                .and_then(|browser| browser.host())
        {
            host.set_zoom_level(f64::from(self.viewport.get().scale).ln() / 1.2_f64.ln());
        }
    }

    fn event(&self, event: WebViewEvent) {
        if (self.closed.get() || self.closing.get()) && !matches!(event, WebViewEvent::Closed) {
            return;
        }
        let result = self.events.borrow_mut().push(event);
        if let Err(error) = result {
            self.overflow(error);
        }
        self.notify();
    }

    fn request(&self, body: WebViewRequest, callback: NativeRequest) {
        let request = match self.requests.borrow_mut().issue(body.clone()) {
            Ok(request) => request,
            Err(error) => {
                self.overflow(error);
                callback.deny();
                return;
            }
        };
        self.request_callbacks
            .borrow_mut()
            .insert(request.serial, callback);
        self.event(WebViewEvent::Requested { request, body });
    }

    fn respond(&self, response: WebViewResponse) -> Result<(), WebViewError> {
        if self.closing.get() || self.closed.get() {
            return Err(WebViewError::Closed);
        }
        let pointer_lock = match &response.result {
            WebViewResponseResult::PointerLock(locked) => Some(*locked),
            _ => None,
        };
        let serial = response.request.serial;
        if !self.request_callbacks.borrow().contains_key(&serial) {
            return Err(WebViewError::Unsupported);
        }
        self.requests.borrow_mut().complete(&response)?;
        let callback = self
            .request_callbacks
            .borrow_mut()
            .remove(&serial)
            .ok_or(WebViewError::Unsupported)?;
        callback.complete(response.result)?;
        if let Some(locked) = pointer_lock {
            self.pointer_lock(locked);
        }
        Ok(())
    }

    fn cancel_requests(&self) {
        let responses = self.requests.borrow_mut().cancel_all();
        let callbacks = std::mem::take(&mut *self.request_callbacks.borrow_mut());
        for response in responses {
            if let Some(callback) = callbacks.get(&response.request.serial) {
                if let Err(error) = callback.clone().complete(response.result) {
                    eprintln!(
                        "CEF request cancellation for {:?}: {error}",
                        response.request
                    );
                }
            }
        }
    }

    fn cookie_manager(&self) -> Result<CookieManager, WebViewError> {
        self.browser()?
            .host()
            .ok_or(WebViewError::Closed)?
            .request_context()
            .and_then(|context| context.cookie_manager(None))
            .ok_or_else(|| WebViewError::Unavailable("CEF cookie manager is unavailable".into()))
    }

    fn begin_cookie_operation(
        &self,
        kind: CookieOperation,
    ) -> Result<WebViewOperationId, WebViewError> {
        if self.closing.get() || self.closed.get() {
            return Err(WebViewError::Closed);
        }
        let operation = self.operations.borrow_mut().issue()?;
        self.cookie_operations
            .borrow_mut()
            .insert(operation.serial, kind);
        Ok(operation)
    }

    fn reject_cookie_start(
        &self,
        operation: WebViewOperationId,
        reason: impl Into<String>,
    ) -> WebViewError {
        self.cookie_operations
            .borrow_mut()
            .remove(&operation.serial);
        if let Err(error) = self.operations.borrow_mut().complete(operation) {
            eprintln!("discard failed CEF cookie operation: {error}");
        }
        WebViewError::Backend(reason.into())
    }

    fn complete_cookie_operation(
        &self,
        operation: WebViewOperationId,
        result: Result<WebViewOperationResult, WebViewError>,
    ) {
        if let Err(error) = self.operations.borrow_mut().complete(operation) {
            eprintln!("ignore stale CEF cookie completion: {error}");
            return;
        }
        let kind = self
            .cookie_operations
            .borrow_mut()
            .remove(&operation.serial);
        let result = match (kind, result) {
            (Some(CookieOperation::Read), Ok(WebViewOperationResult::Cookies(cookies))) => {
                Ok(WebViewOperationResult::Cookies(cookies))
            }
            (Some(CookieOperation::Set), Ok(WebViewOperationResult::CookieSet)) => {
                Ok(WebViewOperationResult::CookieSet)
            }
            (Some(CookieOperation::Clear), Ok(WebViewOperationResult::CookiesCleared)) => {
                Ok(WebViewOperationResult::CookiesCleared)
            }
            (_, Err(error)) => Err(error),
            (None, _) => Err(WebViewError::Unsupported),
            _ => Err(WebViewError::Backend(
                "CEF cookie completion has the wrong operation kind".into(),
            )),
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
                    eprintln!("queue CEF cookie cancellation: {queue_error}");
                });
        }
    }

    fn read_cookies(self: &Rc<Self>, url: &str) -> Result<WebViewOperationId, WebViewError> {
        CookieFilter {
            url: url.into(),
            name: None,
        }
        .validate()?;
        let manager = self.cookie_manager()?;
        let operation = self.begin_cookie_operation(CookieOperation::Read)?;
        let read = Rc::new(CookieRead {
            cookies: RefCell::new(Vec::new()),
            error: RefCell::new(None),
        });
        let mut visitor = CookieReadVisitor::new(Rc::clone(&read));
        let url = CefString::from(url);
        if manager.visit_url_cookies(Some(&url), 1, Some(&mut visitor)) == 0 {
            return Err(self.reject_cookie_start(
                operation,
                "CEF could not read cookies for the requested URL",
            ));
        }
        let error = read.error.borrow_mut().take();
        let result = match error {
            Some(error) => Err(WebViewError::Backend(error)),
            None => Ok(WebViewOperationResult::Cookies(
                read.cookies.borrow().clone(),
            )),
        };
        self.complete_cookie_operation(operation, result);
        Ok(operation)
    }

    fn set_cookie(
        self: &Rc<Self>,
        request: &CookieSetRequest,
    ) -> Result<WebViewOperationId, WebViewError> {
        request.validate()?;
        let manager = self.cookie_manager()?;
        let cookie = cef_cookie_from_portable(&request.cookie)?;
        let operation = self.begin_cookie_operation(CookieOperation::Set)?;
        let url = CefString::from(request.url.as_str());
        let mut callback = CookieSetCallback::new(Rc::clone(self), operation);
        if manager.set_cookie(Some(&url), Some(&cookie), Some(&mut callback)) == 0 {
            return Err(self.reject_cookie_start(operation, "CEF could not start the cookie write"));
        }
        Ok(operation)
    }

    fn clear_cookies(
        self: &Rc<Self>,
        filter: Option<&CookieFilter>,
    ) -> Result<WebViewOperationId, WebViewError> {
        if let Some(filter) = filter {
            filter.validate()?;
        }
        let manager = self.cookie_manager()?;
        let operation = self.begin_cookie_operation(CookieOperation::Clear)?;
        let url = filter.map(|filter| filter.url.clone());
        let names = match filter {
            None => Vec::new(),
            Some(filter) if filter.name.is_some() => {
                vec![filter.name.clone().unwrap_or_default()]
            }
            Some(filter) => {
                let read = Rc::new(CookieRead {
                    cookies: RefCell::new(Vec::new()),
                    error: RefCell::new(None),
                });
                let mut visitor = CookieReadVisitor::new(Rc::clone(&read));
                let url = CefString::from(filter.url.as_str());
                if manager.visit_url_cookies(Some(&url), 1, Some(&mut visitor)) == 0 {
                    return Err(self.reject_cookie_start(
                        operation,
                        "CEF could not enumerate cookies for clearing",
                    ));
                }
                if let Some(error) = read.error.borrow_mut().take() {
                    self.complete_cookie_operation(operation, Err(WebViewError::Backend(error)));
                    return Ok(operation);
                }
                let mut names: Vec<String> = read
                    .cookies
                    .borrow()
                    .iter()
                    .map(|cookie| cookie.name.clone())
                    .collect();
                names.sort();
                names.dedup();
                names
            }
        };
        let clear = Rc::new(CookieClear {
            state: Rc::clone(self),
            operation,
            url,
            remaining: std::cell::Cell::new(if filter.is_none() { 1 } else { names.len() }),
            error: RefCell::new(None),
        });
        clear.start(manager, names);
        Ok(operation)
    }

    fn overflow(&self, error: WebViewError) {
        if self.closed.replace(true) {
            return;
        }
        self.closing.set(true);
        self.pointer_lock(false);
        self.clear_selection();
        self.pixels.borrow_mut().take();
        self.cancel_requests();
        self.fail_cookie_operations(error.clone());
        self.events.borrow_mut().fail(error);
        if let Some(host) = self
            .browser
            .borrow()
            .as_ref()
            .and_then(|browser| browser.host())
        {
            host.close_browser(1);
        }
        self.notify();
    }

    fn page_focus(&self, focused: bool) {
        if self.page_focused.replace(focused) != focused {
            self.event(WebViewEvent::PageFocusChanged { focused });
        }
    }

    fn pointer_lock(&self, locked: bool) {
        if self.pointer_locked.replace(locked) != locked {
            self.event(WebViewEvent::PointerLockChanged { locked });
        }
    }

    fn release_pointer_lock(&self) {
        if !self.pointer_locked.get() {
            return;
        }
        if let Some(browser) = self.browser.borrow().as_ref()
            && let Some(frame) = browser.focused_frame().or_else(|| browser.main_frame())
        {
            let script =
                CefString::from("if (document.pointerLockElement) document.exitPointerLock();");
            frame.execute_java_script(Some(&script), None, 0);
        }
        self.pointer_lock(false);
    }

    fn notify(&self) {
        let waiter = self.waiter.borrow_mut().take();
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }

    fn browser(&self) -> Result<Browser, WebViewError> {
        if self.closing.get() || self.closed.get() {
            return Err(WebViewError::Closed);
        }
        self.browser.borrow().clone().ok_or(WebViewError::Closed)
    }

    fn close(&self) {
        if self.closing.replace(true) || self.closed.get() {
            return;
        }
        self.release_pointer_lock();
        self.clear_selection();
        self.cancel_requests();
        self.fail_cookie_operations(WebViewError::Closed);
        let browser = self.browser.borrow().clone();
        if let Some(host) = browser.and_then(|browser| browser.host()) {
            host.close_browser(1);
        }
    }

    fn clear_selection(&self) {
        self.selection_text.borrow_mut().clear();
    }
}

impl NativeRequest {
    fn deny(self) {
        match self {
            Self::Javascript(callback) => callback.cont(0, None),
            Self::FileChooser(callback) => callback.cancel(),
            Self::Permission(callback) => callback.cont(PermissionRequestResult::DENY),
            Self::MediaPermission { callback, .. } => callback.cancel(),
            Self::DragSource { host, x, y } => finish_drag_source(host, x, y, None),
        }
    }

    fn complete(self, result: WebViewResponseResult) -> Result<(), WebViewError> {
        match (self, result) {
            (Self::Javascript(callback), WebViewResponseResult::JavascriptDialog(response)) => {
                match response {
                    JavascriptDialogResponse::Accept => callback.cont(1, None),
                    JavascriptDialogResponse::Cancel => callback.cont(0, None),
                    JavascriptDialogResponse::Prompt(text) => {
                        callback.cont(1, Some(&text.as_str().into()));
                    }
                    _ => return Err(WebViewError::Unsupported),
                }
                Ok(())
            }
            (Self::FileChooser(callback), WebViewResponseResult::FileChooser(paths)) => {
                let Some(paths) = paths else {
                    callback.cancel();
                    return Ok(());
                };
                let mut list = CefStringList::new();
                for path in paths {
                    let path = path.to_str().ok_or_else(|| {
                        WebViewError::Backend(
                            "selected file path is not valid UTF-8 for CEF".into(),
                        )
                    })?;
                    if !list.append(path) {
                        return Err(WebViewError::Backend(
                            "CEF could not allocate the file selection".into(),
                        ));
                    }
                }
                callback.cont(Some(&mut list));
                Ok(())
            }
            (Self::Permission(callback), WebViewResponseResult::Permission(accepted)) => {
                callback.cont(if accepted {
                    PermissionRequestResult::ACCEPT
                } else {
                    PermissionRequestResult::DENY
                });
                Ok(())
            }
            (Self::Permission(callback), WebViewResponseResult::PointerLock(accepted)) => {
                callback.cont(if accepted {
                    PermissionRequestResult::ACCEPT
                } else {
                    PermissionRequestResult::DENY
                });
                Ok(())
            }
            (
                Self::MediaPermission {
                    callback,
                    requested,
                },
                WebViewResponseResult::Permission(accepted),
            ) => {
                if accepted {
                    callback.cont(requested);
                } else {
                    callback.cancel();
                }
                Ok(())
            }
            (Self::DragSource { host, x, y }, WebViewResponseResult::Drag(effect)) => {
                finish_drag_source(host, x, y, effect);
                Ok(())
            }
            _ => Err(WebViewError::Unsupported),
        }
    }
}

fn drag_effects(mask: DragOperationsMask) -> ui_core::DropEffects {
    use ui_core::{DropEffect, DropEffects};

    let raw = mask.as_ref().0;
    let mut effects = DropEffects::NONE;
    if raw & cef_dll_sys::cef_drag_operations_mask_t::DRAG_OPERATION_COPY.0 != 0 {
        effects |= DropEffects::from_effect(DropEffect::Copy);
    }
    if raw & cef_dll_sys::cef_drag_operations_mask_t::DRAG_OPERATION_MOVE.0 != 0 {
        effects |= DropEffects::from_effect(DropEffect::Move);
    }
    if raw & cef_dll_sys::cef_drag_operations_mask_t::DRAG_OPERATION_LINK.0 != 0 {
        effects |= DropEffects::from_effect(DropEffect::Link);
    }
    effects
}

fn drag_mask(effect: Option<ui_core::DropEffect>) -> DragOperationsMask {
    let operation = match effect {
        Some(ui_core::DropEffect::Copy) => {
            cef_dll_sys::cef_drag_operations_mask_t::DRAG_OPERATION_COPY
        }
        Some(ui_core::DropEffect::Move) => {
            cef_dll_sys::cef_drag_operations_mask_t::DRAG_OPERATION_MOVE
        }
        Some(ui_core::DropEffect::Link) => {
            cef_dll_sys::cef_drag_operations_mask_t::DRAG_OPERATION_LINK
        }
        None => cef_dll_sys::cef_drag_operations_mask_t::DRAG_OPERATION_NONE,
    };
    DragOperationsMask::from(operation)
}

fn finish_drag_source(host: BrowserHost, x: i32, y: i32, effect: Option<ui_core::DropEffect>) {
    host.drag_source_ended_at(x, y, drag_mask(effect));
    host.drag_source_system_drag_ended();
}

wrap_cookie_visitor! {
    struct CookieReadVisitor {
        read: Rc<CookieRead>,
    }
    impl CookieVisitor {
        fn visit(
            &self,
            cookie: Option<&Cookie>,
            _count: i32,
            _total: i32,
            _delete_cookie: Option<&mut i32>,
        ) -> i32 {
            let Some(cookie) = cookie else {
                return 1;
            };
            match cookie_from_cef(cookie) {
                Ok(cookie) => {
                    self.read.cookies.borrow_mut().push(cookie);
                    1
                }
                Err(error) => {
                    *self.read.error.borrow_mut() = Some(error);
                    0
                }
            }
        }
    }
}

wrap_set_cookie_callback! {
    struct CookieSetCallback {
        state: Rc<ViewState>,
        operation: WebViewOperationId,
    }
    impl SetCookieCallback {
        fn on_complete(&self, success: i32) {
            self.state.complete_cookie_operation(
                self.operation,
                if success != 0 {
                    Ok(WebViewOperationResult::CookieSet)
                } else {
                    Err(WebViewError::Backend("CEF rejected the cookie write".into()))
                },
            );
        }
    }
}

wrap_delete_cookies_callback! {
    struct CookieDeleteCallback {
        clear: Rc<CookieClear>,
    }
    impl DeleteCookiesCallback {
        fn on_complete(&self, num_deleted: i32) {
            if num_deleted < 0 {
                self.clear.set_error("CEF failed to clear cookies");
            }
            self.clear.completed_one();
        }
    }
}

impl CookieClear {
    fn start(self: &Rc<Self>, manager: CookieManager, names: Vec<String>) {
        if self.url.is_some() && names.is_empty() {
            self.finish();
            return;
        }
        if self.url.is_none() {
            let mut callback = CookieDeleteCallback::new(Rc::clone(self));
            if manager.delete_cookies(None, None, Some(&mut callback)) == 0 {
                self.set_error("CEF could not clear the profile cookies");
                self.completed_one();
            }
            return;
        }
        for name in names {
            let mut callback = CookieDeleteCallback::new(Rc::clone(self));
            let url = CefString::from(self.url.as_deref().unwrap_or_default());
            let name = CefString::from(name.as_str());
            if manager.delete_cookies(Some(&url), Some(&name), Some(&mut callback)) == 0 {
                self.set_error("CEF could not start clearing cookies");
                self.completed_one();
            }
        }
    }

    fn set_error(&self, error: impl Into<String>) {
        let mut current = self.error.borrow_mut();
        if current.is_none() {
            *current = Some(error.into());
        }
    }

    fn completed_one(&self) {
        self.remaining.set(self.remaining.get().saturating_sub(1));
        if self.remaining.get() == 0 {
            self.finish();
        }
    }

    fn finish(&self) {
        let result = match self.error.borrow_mut().take() {
            Some(error) => Err(WebViewError::Backend(error)),
            None => Ok(WebViewOperationResult::CookiesCleared),
        };
        self.state.complete_cookie_operation(self.operation, result);
    }
}

const WINDOWS_TO_UNIX_EPOCH_MICROSECONDS: i128 = 11_644_473_600_000_000;

fn cookie_from_cef(cookie: &Cookie) -> Result<WebViewCookie, String> {
    let name = cookie.name.to_string();
    let value = cookie.value.to_string();
    if name.is_empty() {
        return Err("CEF returned a cookie with an empty name".into());
    }
    let domain = cookie.domain.to_string();
    let path = cookie.path.to_string();
    let same_site = if cookie.same_site == cef::CookieSameSite::NO_RESTRICTION {
        Some(ui_webview::CookieSameSite::NoRestriction)
    } else if cookie.same_site == cef::CookieSameSite::LAX_MODE {
        Some(ui_webview::CookieSameSite::Lax)
    } else if cookie.same_site == cef::CookieSameSite::STRICT_MODE {
        Some(ui_webview::CookieSameSite::Strict)
    } else {
        None
    };
    Ok(WebViewCookie {
        name,
        value,
        domain: (!domain.is_empty()).then_some(domain),
        path: (!path.is_empty()).then_some(path),
        secure: cookie.secure != 0,
        http_only: cookie.httponly != 0,
        same_site,
        expires: (cookie.has_expires != 0)
            .then(|| system_time_from_cef_basetime(cookie.expires.val))
            .flatten(),
    })
}

fn cef_cookie_from_portable(cookie: &WebViewCookie) -> Result<Cookie, WebViewError> {
    let expires = cookie
        .expires
        .map(cef_basetime_from_system_time)
        .transpose()?
        .unwrap_or_default();
    Ok(Cookie {
        name: CefString::from(cookie.name.as_str()),
        value: CefString::from(cookie.value.as_str()),
        domain: CefString::from(cookie.domain.as_deref().unwrap_or_default()),
        path: CefString::from(cookie.path.as_deref().unwrap_or_default()),
        secure: i32::from(cookie.secure),
        httponly: i32::from(cookie.http_only),
        has_expires: i32::from(cookie.expires.is_some()),
        expires,
        same_site: match cookie.same_site {
            Some(ui_webview::CookieSameSite::NoRestriction) => cef::CookieSameSite::NO_RESTRICTION,
            Some(ui_webview::CookieSameSite::Lax) => cef::CookieSameSite::LAX_MODE,
            Some(ui_webview::CookieSameSite::Strict) => cef::CookieSameSite::STRICT_MODE,
            None => cef::CookieSameSite::UNSPECIFIED,
        },
        priority: CookiePriority::MEDIUM,
        ..Default::default()
    })
}

fn system_time_from_cef_basetime(microseconds: i64) -> Option<SystemTime> {
    let unix_microseconds = i128::from(microseconds) - WINDOWS_TO_UNIX_EPOCH_MICROSECONDS;
    if unix_microseconds >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_micros(
            u64::try_from(unix_microseconds).ok()?,
        ))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_micros(
            u64::try_from(-unix_microseconds).ok()?,
        ))
    }
}

fn cef_basetime_from_system_time(time: SystemTime) -> Result<Basetime, WebViewError> {
    let micros = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i128::try_from(duration.as_micros())
            .map_err(|error| WebViewError::Backend(error.to_string()))?,
        Err(error) => -i128::try_from(error.duration().as_micros())
            .map_err(|overflow| WebViewError::Backend(overflow.to_string()))?,
    };
    let windows_micros = micros
        .checked_add(WINDOWS_TO_UNIX_EPOCH_MICROSECONDS)
        .ok_or_else(|| WebViewError::Backend("cookie expiry is out of range".into()))?;
    Ok(Basetime {
        val: i64::try_from(windows_micros)
            .map_err(|_| WebViewError::Backend("cookie expiry is out of range".into()))?,
    })
}

fn cef_drag_request(
    drag: &mut cef::DragData,
    mask: DragOperationsMask,
    x: i32,
    y: i32,
) -> Option<DragRequest> {
    use std::os::unix::ffi::OsStrExt;
    use ui_core::DropEffect;
    use ui_core::input::dnd::{DragData, DragItem};

    let effects = drag_effects(mask);
    if effects.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    if drag.is_link() != 0 {
        let value = drag.link_url();
        let url = CefString::from(&value).to_string();
        if !url.is_empty() {
            items.push(DragItem {
                mime: "text/uri-list".into(),
                data: format!("{url}\r\n").into_bytes(),
            });
        }
        let value = drag.link_title();
        let title = CefString::from(&value).to_string();
        if !title.is_empty() {
            items.push(DragItem {
                mime: "text/plain".into(),
                data: title.into_bytes(),
            });
        }
    }
    if drag.is_fragment() != 0 {
        let value = drag.fragment_text();
        let text = CefString::from(&value).to_string();
        if !text.is_empty() {
            items.push(DragItem {
                mime: "text/plain".into(),
                data: text.into_bytes(),
            });
        }
        let value = drag.fragment_html();
        let html = CefString::from(&value).to_string();
        if !html.is_empty() {
            items.push(DragItem {
                mime: "text/html".into(),
                data: html.into_bytes(),
            });
        }
    }
    if drag.is_file() != 0 {
        let mut paths = CefStringList::new();
        let mut uris = String::new();
        if drag.file_paths(Some(&mut paths)) != 0 {
            for path in paths {
                let path = std::path::Path::new(&path);
                if !path.is_absolute() {
                    continue;
                }
                let mut uri = String::from("file://");
                for byte in path.as_os_str().as_bytes() {
                    if byte.is_ascii_alphanumeric()
                        || matches!(*byte, b'-' | b'.' | b'_' | b'~' | b'/')
                    {
                        uri.push(char::from(*byte));
                    } else {
                        use std::fmt::Write;
                        let _ = write!(uri, "%{byte:02X}");
                    }
                }
                uris.push_str(&uri);
                uris.push_str("\r\n");
            }
        }
        if !uris.is_empty() {
            items.push(DragItem {
                mime: "text/uri-list".into(),
                data: uris.into_bytes(),
            });
        }
    }
    if items.is_empty() {
        return None;
    }
    let preferred = effects.iter().next().unwrap_or(DropEffect::Copy);
    Some(DragRequest {
        data: DragData::new(items).with_effects(effects, preferred),
        origin: ui_core::Point::new(x as f32, y as f32),
        image: None,
    })
}

wrap_render_handler! {
    struct ViewRenderHandler { state: Rc<ViewState> }
    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let (width, height) = self.state.view_extent();
                *rect = Rect { x: 0, y: 0, width, height };
            }
        }
        fn screen_info(&self, _browser: Option<&mut Browser>, info: Option<&mut ScreenInfo>) -> i32 {
            let Some(info) = info else { return 0; };
            let viewport = self.state.viewport.get();
            info.device_scale_factor = if self.state.copier.is_some() { 1.0 } else { viewport.scale };
            info.depth = 32;
            info.depth_per_component = 8;
            let (width, height) = self.state.view_extent();
            info.rect = Rect { x: 0, y: 0, width, height };
            info.available_rect = info.rect.clone();
            1
        }
        fn on_paint(&self, _browser: Option<&mut Browser>, kind: PaintElementType, _dirty: Option<&[Rect]>, buffer: *const u8, width: i32, height: i32) {
            if kind != PaintElementType::VIEW || self.state.closing.get() || buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }
            let Some(length) = (width as usize).checked_mul(height as usize).and_then(|area| area.checked_mul(4)) else {
                self.state.event(WebViewEvent::ProcessFailed("CEF frame dimensions overflow".into()));
                return;
            };
            if length > isize::MAX as usize {
                self.state.event(WebViewEvent::ProcessFailed("CEF frame exceeds addressable memory".into()));
                return;
            }
            // SAFETY: CEF owns width*height*4 readable bytes for this callback; the copy outlives it.
            let source = unsafe { std::slice::from_raw_parts(buffer, length) };
            match WebViewPixels::from_premultiplied(width as u32, height as u32, source) {
                Ok(pixels) => {
                    *self.state.pixels.borrow_mut() = Some(WebViewFrame::Pixels(pixels));
                    self.state.notify();
                }
                Err(error) => self.state.event(WebViewEvent::ProcessFailed(error.to_string())),
            }
        }
        fn on_accelerated_paint(&self, _browser: Option<&mut Browser>, kind: PaintElementType, _dirty: Option<&[Rect]>, info: Option<&AcceleratedPaintInfo>) {
            if kind != PaintElementType::VIEW || self.state.closing.get() { return; }
            let Some(info) = info else { return; };
            let result = (|| {
                let copier = self.state.copier.as_ref().ok_or(WebViewError::Unsupported)?;
                if info.plane_count != 1 { return Err(WebViewError::Backend("CEF GPU frame must contain one RGBA plane".into())); }
                let format = if info.format == ColorType::BGRA_8888 { 0x3432_5241 }
                    else if info.format == ColorType::RGBA_8888 { 0x3432_4241 }
                    else { return Err(WebViewError::Unsupported); };
                let plane = info.planes.first().ok_or(WebViewError::Unsupported)?;
                let width = u32::try_from(info.extra.coded_size.width).map_err(|_| WebViewError::InvalidSize)?;
                let height = u32::try_from(info.extra.coded_size.height).map_err(|_| WebViewError::InvalidSize)?;
                let description = ui_gpu_egl::DmaBufDesc {
                    fd: plane.fd, width, height, stride: plane.stride,
                    offset: u32::try_from(plane.offset).map_err(|_| WebViewError::InvalidSize)?,
                    modifier: info.modifier, format,
                };
                let rect = &info.extra.content_rect;
                let visible = &info.extra.visible_rect;
                let x = rect.x.max(visible.x).max(0);
                let y = rect.y.max(visible.y).max(0);
                let right = (i64::from(rect.x) + i64::from(rect.width)).min(i64::from(visible.x) + i64::from(visible.width));
                let bottom = (i64::from(rect.y) + i64::from(rect.height)).min(i64::from(visible.y) + i64::from(visible.height));
                let region = [x as u32, y as u32,
                    u32::try_from(right - i64::from(x)).map_err(|_| WebViewError::InvalidSize)?,
                    u32::try_from(bottom - i64::from(y)).map_err(|_| WebViewError::InvalidSize)?];
                let image = copier.copy_region(&description, region).map_err(|error| WebViewError::Backend(error.to_string()))?;
                Ok(WebViewFrame::Texture(Rc::new(GpuSurface(image))))
            })();
            match result {
                Ok(frame) => { *self.state.pixels.borrow_mut() = Some(frame); self.state.notify(); }
                Err(error) => self.state.event(WebViewEvent::ProcessFailed(error.to_string())),
            }
        }
        fn on_ime_composition_range_changed(&self, _browser: Option<&mut Browser>, selected_range: Option<&Range>, character_bounds: Option<&[Rect]>) {
            let rect = ime_caret_from_composition(
                selected_range,
                character_bounds,
                self.state.input_scale(),
            );
            self.state.event(WebViewEvent::ImeCaretChanged { rect });
        }
        fn on_text_selection_changed(&self, _browser: Option<&mut Browser>, selected_text: Option<&CefString>, _selected_range: Option<&Range>) {
            *self.state.selection_text.borrow_mut() =
                selected_text.map_or_else(String::new, ToString::to_string);
        }
        fn start_dragging(
            &self,
            browser: Option<&mut Browser>,
            drag: Option<&mut cef::DragData>,
            allowed_ops: DragOperationsMask,
            x: i32,
            y: i32,
        ) -> i32 {
            if self.state.closing.get() || self.state.closed.get() {
                return 0;
            }
            let (Some(browser), Some(drag)) = (browser, drag) else {
                return 0;
            };
            let Some(host) = browser.host() else {
                return 0;
            };
            let Some(request) = cef_drag_request(drag, allowed_ops, x, y) else {
                return 0;
            };
            self.state.request(
                WebViewRequest::Drag(request),
                NativeRequest::DragSource { host, x, y },
            );
            1
        }
    }
}

wrap_display_handler! {
    struct ViewDisplayHandler { state: Rc<ViewState> }
    impl DisplayHandler {
        fn on_cursor_change(&self, _browser: Option<&mut Browser>, _cursor: std::os::raw::c_ulong, type_: CursorType, _custom: Option<&CursorInfo>) -> i32 {
            let shape = cursor_shape(type_);
            self.state.event(WebViewEvent::CursorChanged { shape });
            1
        }
    }
}

wrap_life_span_handler! {
    struct LifeHandler { state: Rc<ViewState> }
    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            *self.state.browser.borrow_mut() = browser.cloned();
            self.state.apply_scale();
        }
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            self.state.cancel_requests();
            self.state.closed.set(true);
            self.state.browser.borrow_mut().take();
            self.state.pixels.borrow_mut().take();
            self.state.clear_selection();
            self.state.events.borrow_mut().close();
            self.state.notify();
        }
        fn on_before_popup(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _popup_id: i32, url: Option<&CefString>, name: Option<&CefString>, disposition: WindowOpenDisposition, gesture: i32, _features: Option<&PopupFeatures>, _window: Option<&mut WindowInfo>, _client: Option<&mut Option<Client>>, _settings: Option<&mut BrowserSettings>, _extra: Option<&mut Option<DictionaryValue>>, _access: Option<&mut i32>) -> i32 {
            self.state.event(WebViewEvent::PopupRequested(PopupRequest {
                url: url.map_or_else(String::new, ToString::to_string),
                target_frame_name: name.map_or_else(String::new, ToString::to_string),
                disposition: popup_disposition(disposition),
                user_gesture: gesture != 0,
            }));
            // OSR has no native window owned by the engine; the host handles the request.
            1
        }
    }
}

wrap_load_handler! {
    struct LoadHandlerImpl { state: Rc<ViewState> }
    impl LoadHandler {
        fn on_loading_state_change(&self, _browser: Option<&mut Browser>, loading: i32, _back: i32, _forward: i32) {
            self.state.apply_scale();
            self.state.event(WebViewEvent::Loading(loading != 0));
        }
        fn on_load_error(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, code: Errorcode, reason: Option<&CefString>, url: Option<&CefString>) {
            if frame.is_some_and(|frame| frame.is_main() != 0) && code != Errorcode::ABORTED {
                self.state.event(WebViewEvent::LoadFailed {
                    url: url.map_or_else(String::new, |url| url.to_string()),
                    reason: reason.map_or_else(String::new, |reason| reason.to_string()),
                });
            }
        }
    }
}

wrap_focus_handler! {
    struct ViewFocusHandler { state: Rc<ViewState> }
    impl FocusHandler {
        fn on_take_focus(&self, _browser: Option<&mut Browser>, next: i32) {
            self.state.event(WebViewEvent::FocusMoveRequested { next: next != 0 });
        }
    }
}

wrap_jsdialog_handler! {
    struct ViewJavascriptHandler { state: Rc<ViewState> }
    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut i32>,
        ) -> i32 {
            let Some(callback) = callback.cloned() else { return 0; };
            let kind = if dialog_type == JsdialogType::ALERT {
                JavascriptDialogKind::Alert
            } else if dialog_type == JsdialogType::CONFIRM {
                JavascriptDialogKind::Confirm
            } else if dialog_type == JsdialogType::PROMPT {
                JavascriptDialogKind::Prompt
            } else {
                return 0;
            };
            if let Some(suppress_message) = suppress_message {
                *suppress_message = 1;
            }
            self.state.request(
                WebViewRequest::Dialog(DialogRequest::Javascript(JavascriptDialogRequest {
                    kind,
                    message: message_text.map_or_else(String::new, ToString::to_string),
                    default_prompt: default_prompt_text
                        .map_or_else(String::new, ToString::to_string),
                    origin_url: origin_url.map_or_else(String::new, ToString::to_string),
                })),
                NativeRequest::Javascript(callback),
            );
            1
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            message_text: Option<&CefString>,
            _is_reload: i32,
            callback: Option<&mut JsdialogCallback>,
        ) -> i32 {
            let Some(callback) = callback.cloned() else { return 0; };
            self.state.request(
                WebViewRequest::Dialog(DialogRequest::Javascript(JavascriptDialogRequest {
                    kind: JavascriptDialogKind::BeforeUnload,
                    message: message_text.map_or_else(String::new, ToString::to_string),
                    default_prompt: String::new(),
                    origin_url: String::new(),
                })),
                NativeRequest::Javascript(callback),
            );
            1
        }
    }
}

wrap_dialog_handler! {
    struct ViewFileDialogHandler { state: Rc<ViewState> }
    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            mode: FileDialogMode,
            title: Option<&CefString>,
            default_file_path: Option<&CefString>,
            accept_filters: Option<&mut CefStringList>,
            accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> i32 {
            let Some(callback) = callback.cloned() else { return 0; };
            let mode = if mode == FileDialogMode::OPEN {
                FileChooserMode::Open
            } else if mode == FileDialogMode::OPEN_MULTIPLE {
                FileChooserMode::OpenMultiple
            } else if mode == FileDialogMode::SAVE {
                FileChooserMode::Save
            } else {
                callback.cancel();
                return 1;
            };
            let mut accept_types = string_list(accept_filters);
            if accept_types.is_empty() {
                accept_types = string_list(accept_extensions);
            }
            self.state.request(
                WebViewRequest::Dialog(DialogRequest::FileChooser(FileChooserRequest {
                    mode,
                    title: title.map_or_else(String::new, ToString::to_string),
                    default_file_name: default_file_path
                        .map_or_else(String::new, ToString::to_string),
                    accept_types,
                })),
                NativeRequest::FileChooser(callback),
            );
            1
        }
    }
}

wrap_permission_handler! {
    struct ViewPermissionHandler { state: Rc<ViewState> }
    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            let Some(callback) = callback.cloned() else { return 0; };
            self.state.request(
                WebViewRequest::Dialog(DialogRequest::Permission(PermissionRequest {
                    origin_url: requesting_origin
                        .map_or_else(String::new, ToString::to_string),
                    permissions: media_permission_names(requested_permissions),
                })),
                NativeRequest::MediaPermission {
                    callback,
                    requested: requested_permissions,
                },
            );
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            let Some(callback) = callback.cloned() else { return 0; };
            let pointer_lock =
                requested_permissions == PermissionRequestTypes::POINTER_LOCK.get_raw();
            let origin_url = requesting_origin.map_or_else(String::new, ToString::to_string);
            self.state.request(
                if pointer_lock {
                    WebViewRequest::PointerLock(PointerLockRequest { origin_url })
                } else {
                    WebViewRequest::Dialog(DialogRequest::Permission(PermissionRequest {
                        origin_url,
                        permissions: permission_names(requested_permissions),
                    }))
                },
                NativeRequest::Permission(callback),
            );
            1
        }
    }
}

wrap_request_handler! {
    struct RequestHandlerImpl { state: Rc<ViewState> }
    impl RequestHandler {
        fn on_render_process_terminated(&self, _browser: Option<&mut Browser>, status: TerminationStatus, code: i32, reason: Option<&CefString>) {
            self.state.pixels.borrow_mut().take();
            self.state.event(WebViewEvent::ProcessFailed(format!("{status:?} ({code}): {}", reason.map_or_else(String::new, |reason| reason.to_string()))));
        }
    }
}

wrap_client! {
    struct ViewClient {
        state: Rc<ViewState>,
        display: DisplayHandler,
        render: RenderHandler,
        life: LifeSpanHandler,
        load: LoadHandler,
        focus: FocusHandler,
        javascript: JsdialogHandler,
        file_dialog: DialogHandler,
        permission: PermissionHandler,
        request: RequestHandler,
    }
    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> { Some(self.display.clone()) }
        fn render_handler(&self) -> Option<RenderHandler> { Some(self.render.clone()) }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(self.life.clone()) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(self.load.clone()) }
        fn focus_handler(&self) -> Option<FocusHandler> { Some(self.focus.clone()) }
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> { Some(self.javascript.clone()) }
        fn dialog_handler(&self) -> Option<DialogHandler> { Some(self.file_dialog.clone()) }
        fn permission_handler(&self) -> Option<PermissionHandler> { Some(self.permission.clone()) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(self.request.clone()) }
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            if source_process != ProcessId::RENDERER {
                return 0;
            }
            let Some(message) = message else { return 0; };
            let name = CefStringUtf16::from(&message.name()).to_string();
            let enabled = message
                .argument_list()
                .is_some_and(|arguments| arguments.bool(0) != 0);
            match name.as_str() {
                PAGE_FOCUS_MESSAGE => {
                    self.state.page_focus(enabled);
                    1
                }
                PAGE_POINTER_LOCK_MESSAGE => {
                    self.state.pointer_lock(enabled);
                    1
                }
                _ => 0,
            }
        }
    }
}

/// Main-thread CEF environment. Creating a second environment in a process is rejected.
pub struct CefWebViews {
    copier: Option<Rc<ui_gpu_egl::external::DmaBufCopier>>,
    request_context: Option<RequestContext>,
    schedule: Arc<Schedule>,
    views: RefCell<Vec<Rc<ViewState>>>,
    next_id: Cell<u64>,
    servicing: Cell<bool>,
    stopping: Cell<bool>,
    last_service: Cell<Instant>,
    _app: cef::App,
}

impl CefWebViews {
    pub fn open(options: CefOptions, wake: Arc<dyn Waker>) -> Result<Rc<Self>, WebViewError> {
        // SAFETY: gettid and getpid have no preconditions; Chromium requires the process main thread.
        if unsafe { libc::gettid() != libc::getpid() } {
            return Err(WebViewError::Backend(
                "CEF must initialize on the process main thread".into(),
            ));
        }
        for path in [
            &options.library,
            &options.helper,
            &options.resources,
            &options.locales,
            &options.cache,
        ] {
            if !path.is_absolute() {
                return Err(WebViewError::Unavailable(format!(
                    "CEF path must be absolute: {}",
                    path.display()
                )));
            }
        }
        if !options.helper.is_file() {
            return Err(WebViewError::Unavailable(format!(
                "CEF subprocess helper is missing: {}",
                options.helper.display()
            )));
        }
        for resource in ["resources.pak", "icudtl.dat"] {
            if !options.resources.join(resource).is_file() {
                return Err(WebViewError::Unavailable(format!(
                    "CEF resource is missing: {}; set UI_WEBVIEW_CEF_ROOT to a CEF runtime directory",
                    options.resources.join(resource).display()
                )));
            }
        }
        if !options.locales.is_dir() {
            return Err(WebViewError::Unavailable(format!(
                "CEF locales directory is missing: {}",
                options.locales.display()
            )));
        }
        let library = load_runtime(&options.library)?;
        let library = library
            .to_str()
            .ok_or_else(|| {
                WebViewError::Unavailable(
                    "CEF library path must be valid UTF-8 for subprocess switches".into(),
                )
            })?
            .to_owned();
        let arguments = Arguments::new()?;
        let schedule = Arc::new(Schedule {
            deadline: Mutex::new(None),
            wake,
        });
        let copier = match options.rendering {
            CefRendering::Software => None,
            mode => match if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                ui_gpu_egl::external::DmaBufCopier::open()
            } else {
                Err(ui_gpu_egl::GpuError::Egl(
                    "GPU browser needs a Wayland display".into(),
                ))
            } {
                Ok(copier) => Some(Rc::new(copier)),
                Err(error) if mode == CefRendering::Automatic => {
                    eprintln!("CEF GPU unavailable, using software: {error}");
                    None
                }
                Err(error) => return Err(WebViewError::Unavailable(error.to_string())),
            },
        };
        if INITIALIZED.swap(true, Ordering::AcqRel) {
            return Err(WebViewError::Backend(
                "CEF can only initialize once per process".into(),
            ));
        }
        let mut app = BrowserApp::new(
            ProcessHandler::new(Arc::clone(&schedule), library),
            PageFocusProcessHandler::new(),
            copier
                .as_ref()
                .map(|copier| copier.render_node().to_owned()),
        );
        let settings = Settings {
            windowless_rendering_enabled: 1,
            external_message_pump: 1,
            browser_subprocess_path: options.helper.to_string_lossy().as_ref().into(),
            resources_dir_path: options.resources.to_string_lossy().as_ref().into(),
            locales_dir_path: options.locales.to_string_lossy().as_ref().into(),
            root_cache_path: options.cache.to_string_lossy().as_ref().into(),
            ..Default::default()
        };
        if cef::initialize(
            Some(&arguments.main),
            Some(&settings),
            Some(&mut app),
            std::ptr::null_mut(),
        ) == 0
        {
            // CEF requires immediate process exit after failed initialization, including singleton relaunch.
            std::process::exit(cef::get_exit_code());
        }
        let request_context = cef::request_context_create_context(
            Some(&RequestContextSettings {
                cache_path: options.cache.to_string_lossy().as_ref().into(),
                persist_session_cookies: 1,
                ..Default::default()
            }),
            None,
        )
        .ok_or_else(|| {
            WebViewError::Backend("CEF could not create the persistent request context".into())
        })?;
        Ok(Rc::new(Self {
            copier,
            request_context: Some(request_context),
            schedule,
            views: RefCell::new(Vec::new()),
            next_id: Cell::new(1),
            servicing: Cell::new(false),
            stopping: Cell::new(false),
            last_service: Cell::new(Instant::now()),
            _app: app,
        }))
    }
}

impl WebViewHost for CefWebViews {
    fn capabilities(&self) -> WebViewCapabilities {
        WebViewCapabilities {
            carrier: if self.copier.is_some() {
                WebViewCarrier::Texture
            } else {
                WebViewCarrier::Pixels
            },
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
                delete_surrounding: false,
                surrounding_text: false,
                purpose_and_hints: false,
                caret_geometry: true,
            }),
            cursor: Some(CursorCapabilities {
                named_shapes: true,
                custom_images: false,
                hidden: false,
            }),
            clipboard: Some(ClipboardCapabilities {
                read_text: true,
                write_text: true,
                read_bytes: false,
                write_bytes: false,
                change_count: false,
            }),
            cookies: Some(ui_webview::CookieCapabilities {
                read: true,
                write: true,
                clear: true,
                clear_all: true,
                http_only: true,
            }),
            drag_drop: Some(DragDropCapabilities {
                page_source: true,
                page_target: false,
                custom_image: false,
            }),
            dialogs: Some(DialogCapabilities {
                javascript: true,
                file_chooser: true,
                permissions: true,
            }),
            accessibility: None,
        }
    }

    fn create(&self, options: WebViewOptions) -> Result<Rc<dyn WebView>, WebViewError> {
        if self.stopping.get() {
            return Err(WebViewError::Closed);
        }
        let viewport = options.viewport.validate()?;
        let id = self.next_id.get();
        self.next_id.set(
            id.checked_add(1)
                .ok_or_else(|| WebViewError::Backend("webview identity exhausted".into()))?,
        );
        let state = Rc::new(ViewState {
            id: WebViewId(id),
            viewport: Cell::new(viewport),
            browser: RefCell::new(None),
            closing: Cell::new(false),
            closed: Cell::new(false),
            pixels: RefCell::new(None),
            copier: self.copier.clone(),
            events: RefCell::new(WebViewEventQueue::new()),
            requests: RefCell::new(PendingWebViewRequests::new(WebViewId(id))),
            request_callbacks: RefCell::new(FastMap::default()),
            operations: RefCell::new(PendingWebViewOperations::new(WebViewId(id))),
            cookie_operations: RefCell::new(FastMap::default()),
            waiter: RefCell::new(None),
            page_focused: Cell::new(false),
            native_focused: Cell::new(false),
            pointer_locked: Cell::new(false),
            selection_text: RefCell::new(String::new()),
        });
        let mut client = ViewClient::new(
            Rc::clone(&state),
            ViewDisplayHandler::new(Rc::clone(&state)),
            ViewRenderHandler::new(Rc::clone(&state)),
            LifeHandler::new(Rc::clone(&state)),
            LoadHandlerImpl::new(Rc::clone(&state)),
            ViewFocusHandler::new(Rc::clone(&state)),
            ViewJavascriptHandler::new(Rc::clone(&state)),
            ViewFileDialogHandler::new(Rc::clone(&state)),
            ViewPermissionHandler::new(Rc::clone(&state)),
            RequestHandlerImpl::new(Rc::clone(&state)),
        );
        let window = WindowInfo {
            windowless_rendering_enabled: 1,
            shared_texture_enabled: i32::from(self.copier.is_some()),
            ..Default::default()
        };
        let settings = BrowserSettings {
            windowless_frame_rate: 30,
            background_color: 0xffffffff,
            javascript_access_clipboard: State::DISABLED,
            ..Default::default()
        };
        let mut context = self.request_context.clone();
        let browser = cef::browser_host_create_browser_sync(
            Some(&window),
            Some(&mut client),
            Some(&options.url.as_str().into()),
            Some(&settings),
            None,
            context.as_mut(),
        )
        .ok_or_else(|| {
            WebViewError::Backend("CEF could not create an off-screen browser".into())
        })?;
        *state.browser.borrow_mut() = Some(browser);
        self.views.borrow_mut().push(Rc::clone(&state));
        Ok(Rc::new(CefView { state }))
    }

    fn pump(&self) {
        if self.servicing.replace(true) {
            return;
        }
        match self.schedule.deadline.lock() {
            Ok(mut deadline) => *deadline = None,
            Err(error) => eprintln!("CEF schedule lock: {error}"),
        }
        cef::do_message_loop_work();
        self.last_service.set(Instant::now());
        self.views.borrow_mut().retain(|state| !state.closed.get());
        self.servicing.set(false);
    }

    fn next_deadline(&self) -> Option<Instant> {
        let periodic = self.last_service.get() + SERVICE_INTERVAL;
        match self.schedule.deadline.lock() {
            Ok(deadline) => Some(deadline.map_or(periodic, |deadline| deadline.min(periodic))),
            Err(error) => {
                eprintln!("CEF schedule lock: {error}");
                Some(periodic)
            }
        }
    }

    fn close_all(&self) {
        self.stopping.set(true);
        let views = self.views.borrow().clone();
        for view in views {
            view.close();
        }
    }

    fn is_idle(&self) -> bool {
        self.views.borrow().is_empty()
    }
}

impl Drop for CefWebViews {
    fn drop(&mut self) {
        self.close_all();
        let until = Instant::now() + Duration::from_secs(5);
        while !self.is_idle() && Instant::now() < until {
            self.pump();
            std::thread::sleep(Duration::from_millis(1));
        }
        if self.is_idle() {
            cef::shutdown();
        } else {
            // CEF forbids shutdown with live browsers; keep callback objects alive until process exit.
            eprintln!("CEF close timed out; runtime retained until process exit");
            std::mem::forget(std::mem::take(self.views.get_mut()));
        }
    }
}

struct CefView {
    state: Rc<ViewState>,
}

struct GpuSurface(Arc<ui_gpu_egl::external::DmaBufImage>);

impl WebViewSurface for GpuSurface {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn image(&self, image_id: u64) -> Option<ui_core::render::draw::ImageEntry> {
        Some(ui_core::render::draw::ImageEntry {
            id: image_id,
            width: self.0.width,
            height: self.0.height,
            source: ui_core::render::draw::ImageSource::External(self.0.clone()),
            colour: ui_core::foundation::colour::ContentColour::SDR,
            sampling: ui_core::render::draw::Sampling::Smooth,
        })
    }
}

fn modifiers(value: WebViewModifiers) -> u32 {
    (u32::from(value.shift) << 1)
        | (u32::from(value.control) << 2)
        | (u32::from(value.alt) << 3)
        | (u32::from(value.left_button) << 4)
        | (u32::from(value.middle_button) << 5)
        | (u32::from(value.right_button) << 6)
        | (u32::from(value.meta) << 7)
}

fn mouse(x: f32, y: f32, flags: WebViewModifiers) -> MouseEvent {
    MouseEvent {
        x: x.round() as i32,
        y: y.round() as i32,
        modifiers: modifiers(flags),
    }
}

fn wheel_phase(scroll: ui_core::input::scroll::ScrollInput) -> WheelEventPhase {
    let phase = if scroll.phase_y != ui_core::input::scroll::ScrollPhase::Unspecified {
        scroll.phase_y
    } else {
        scroll.phase_x
    };
    match phase {
        ui_core::input::scroll::ScrollPhase::Started => WheelEventPhase::BEGAN,
        ui_core::input::scroll::ScrollPhase::Updated => WheelEventPhase::CHANGED,
        ui_core::input::scroll::ScrollPhase::Ended => WheelEventPhase::ENDED,
        ui_core::input::scroll::ScrollPhase::Momentum
        | ui_core::input::scroll::ScrollPhase::Unspecified => WheelEventPhase::NONE,
    }
}

fn wheel_momentum_phase(scroll: ui_core::input::scroll::ScrollInput) -> WheelEventPhase {
    if scroll.phase_y == ui_core::input::scroll::ScrollPhase::Momentum
        || scroll.phase_x == ui_core::input::scroll::ScrollPhase::Momentum
    {
        WheelEventPhase::CHANGED
    } else {
        WheelEventPhase::NONE
    }
}

fn ime_caret_from_composition(
    selected_range: Option<&Range>,
    character_bounds: Option<&[Rect]>,
    scale: f32,
) -> Option<WebViewRect> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let bounds = character_bounds.filter(|bounds| !bounds.is_empty())?;
    let caret = selected_range.map_or(bounds.len(), |range| range.to as usize);
    let (x, y, width, height) = if let Some(bound) = bounds.get(caret) {
        (
            i64::from(bound.x),
            i64::from(bound.y),
            i64::from(bound.width.max(1)),
            i64::from(bound.height.max(1)),
        )
    } else {
        let bound = bounds.last()?;
        (
            i64::from(bound.x) + i64::from(bound.width.max(1)),
            i64::from(bound.y),
            1,
            i64::from(bound.height.max(1)),
        )
    };
    Some(WebViewRect {
        x: x as f32 / scale,
        y: y as f32 / scale,
        width: width as f32 / scale,
        height: height as f32 / scale,
    })
}

fn key_codes(key: ui_core::Key) -> Result<(i32, i32), WebViewError> {
    use ui_core::Key;
    Ok(match key {
        Key::Escape => (0xff1b, 0x1b),
        Key::Enter => (0xff0d, 0x0d),
        Key::Space => (0x20, 0x20),
        Key::Tab => (0xff09, 0x09),
        Key::Backspace => (0xff08, 0x08),
        Key::Delete => (0xffff, 0x2e),
        Key::Insert => (0xff63, 0x2d),
        Key::Home => (0xff50, 0x24),
        Key::End => (0xff57, 0x23),
        Key::PageUp => (0xff55, 0x21),
        Key::PageDown => (0xff56, 0x22),
        Key::Left => (0xff51, 0x25),
        Key::Up => (0xff52, 0x26),
        Key::Right => (0xff53, 0x27),
        Key::Down => (0xff54, 0x28),
        Key::Print => (0xff61, 0x2c),
        Key::Menu => (0xff67, 0x5d),
        Key::Function(number @ 1..=24) => (0xffbd + i32::from(number), 0x6f + i32::from(number)),
        Key::Char(character) if character.is_ascii_alphanumeric() => {
            (character as i32, character.to_ascii_uppercase() as i32)
        }
        _ => return Err(WebViewError::Unsupported),
    })
}

impl WebView for CefView {
    fn id(&self) -> WebViewId {
        self.state.id
    }

    fn capabilities(&self) -> WebViewCapabilities {
        WebViewCapabilities {
            carrier: if self.state.copier.is_some() {
                WebViewCarrier::Texture
            } else {
                WebViewCarrier::Pixels
            },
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
                delete_surrounding: false,
                surrounding_text: false,
                purpose_and_hints: false,
                caret_geometry: true,
            }),
            cursor: Some(CursorCapabilities {
                named_shapes: true,
                custom_images: false,
                hidden: false,
            }),
            clipboard: Some(ClipboardCapabilities {
                read_text: true,
                write_text: true,
                read_bytes: false,
                write_bytes: false,
                change_count: false,
            }),
            cookies: Some(ui_webview::CookieCapabilities {
                read: true,
                write: true,
                clear: true,
                clear_all: true,
                http_only: true,
            }),
            drag_drop: Some(DragDropCapabilities {
                page_source: true,
                page_target: false,
                custom_image: false,
            }),
            dialogs: Some(DialogCapabilities {
                javascript: true,
                file_chooser: true,
                permissions: true,
            }),
            accessibility: None,
        }
    }
    fn navigate(&self, url: &str) -> Result<(), WebViewError> {
        let frame = self
            .state
            .browser()?
            .main_frame()
            .ok_or(WebViewError::Closed)?;
        frame.load_url(Some(&url.into()));
        Ok(())
    }
    fn read_cookies(&self, url: &str) -> Result<WebViewOperationId, WebViewError> {
        self.state.read_cookies(url)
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
    fn resize(&self, viewport: WebViewViewport) -> Result<(), WebViewError> {
        let viewport = viewport.validate()?;
        let host = self.state.browser()?.host().ok_or(WebViewError::Closed)?;
        self.state.viewport.set(viewport);
        self.state.apply_scale();
        host.notify_screen_info_changed();
        host.was_resized();
        Ok(())
    }
    fn set_visible(&self, visible: bool) -> Result<(), WebViewError> {
        let host = self.state.browser()?.host().ok_or(WebViewError::Closed)?;
        host.was_hidden(i32::from(!visible));
        if !visible {
            self.state.release_pointer_lock();
            self.state.clear_selection();
            host.set_focus(0);
            self.state.page_focus(false);
        } else if self.state.native_focused.get() {
            host.set_focus(1);
        }
        Ok(())
    }
    fn set_focus(&self, focused: bool) -> Result<(), WebViewError> {
        let host = self.state.browser()?.host().ok_or(WebViewError::Closed)?;
        host.set_focus(i32::from(focused));
        self.state.native_focused.set(focused);
        if !focused {
            self.state.release_pointer_lock();
            self.state.clear_selection();
            self.state.page_focus(false);
        }
        Ok(())
    }
    fn input(&self, input: WebViewInput) -> Result<(), WebViewError> {
        let browser = self.state.browser()?;
        let mut host = browser.host().ok_or(WebViewError::Closed)?;
        let scale = self.state.input_scale();
        match input {
            WebViewInput::PointerCancelled => host.send_capture_lost_event(),
            WebViewInput::PointerMove {
                x,
                y,
                leave,
                modifiers,
            } => host.send_mouse_move_event(
                Some(&mouse(x * scale, y * scale, modifiers)),
                i32::from(leave),
            ),
            WebViewInput::PointerMotion {
                delta_x,
                delta_y,
                modifiers: flags,
            } => {
                if !self.state.pointer_locked.get() {
                    return Err(WebViewError::Unsupported);
                }
                host.send_mouse_event(Some(&MouseInputEvent {
                    type_: MouseInputEventType::MOVE,
                    // CEF forwards device movement when the relative-motion bit is set.
                    modifiers: self::modifiers(flags) | (1 << 20),
                    movement_x: signed_pixels(delta_x * scale),
                    movement_y: signed_pixels(delta_y * scale),
                    is_raw_movement_event: 1,
                    pointer_type: PointerType::MOUSE,
                    pointer_id: i32::MAX,
                    ..Default::default()
                }))
            }
            WebViewInput::PointerButton {
                x,
                y,
                button,
                pressed,
                clicks,
                modifiers,
            } => {
                let button = match button {
                    WebViewButton::Left => MouseButtonType::LEFT,
                    WebViewButton::Middle => MouseButtonType::MIDDLE,
                    WebViewButton::Right => MouseButtonType::RIGHT,
                };
                host.send_mouse_click_event(
                    Some(&mouse(x * scale, y * scale, modifiers)),
                    button,
                    i32::from(!pressed),
                    i32::from(clicks.max(1)),
                );
            }
            WebViewInput::Scroll {
                x,
                y,
                delta_x,
                delta_y,
                scroll,
                modifiers,
            } => host.send_wheel_event(Some(&WheelInputEvent {
                x: x * scale,
                y: y * scale,
                delta_x: -delta_x * scale,
                delta_y: -delta_y * scale,
                wheel_ticks_x: if scroll.precision
                    == ui_core::input::scroll::ScrollPrecision::Discrete
                {
                    -delta_x / PIXELS_PER_SCROLL_TICK
                } else {
                    0.0
                },
                wheel_ticks_y: if scroll.precision
                    == ui_core::input::scroll::ScrollPrecision::Discrete
                {
                    -delta_y / PIXELS_PER_SCROLL_TICK
                } else {
                    0.0
                },
                delta_units: if scroll.precision
                    == ui_core::input::scroll::ScrollPrecision::Discrete
                {
                    GestureScrollUnits::PIXEL
                } else {
                    GestureScrollUnits::PRECISE_PIXEL
                },
                phase: wheel_phase(scroll),
                momentum_phase: wheel_momentum_phase(scroll),
                timestamp: scroll.time.map_or(0, |milliseconds| {
                    i64::from(milliseconds).saturating_mul(1000)
                }),
                modifiers: self::modifiers(modifiers),
                ..Default::default()
            })),
            WebViewInput::Key {
                key,
                pressed,
                modifiers: flags,
            } => {
                let (native_key_code, windows_key_code) = key_codes(key)?;
                host.send_key_event(Some(&KeyEvent {
                    type_: if pressed {
                        KeyEventType::RAWKEYDOWN
                    } else {
                        KeyEventType::KEYUP
                    },
                    native_key_code,
                    windows_key_code,
                    modifiers: modifiers(flags),
                    ..Default::default()
                }));
            }
            WebViewInput::Text(text) => {
                for character in text.encode_utf16() {
                    host.send_key_event(Some(&KeyEvent {
                        type_: KeyEventType::CHAR,
                        character,
                        unmodified_character: character,
                        ..Default::default()
                    }));
                }
            }
            WebViewInput::Ime(update) => apply_ime(&mut host, update)?,
            WebViewInput::Edit(edit) => {
                let frame = browser
                    .focused_frame()
                    .or_else(|| browser.main_frame())
                    .ok_or(WebViewError::Closed)?;
                match edit {
                    WebViewEdit::Copy | WebViewEdit::Cut => {
                        let selection = self.state.selection_text.borrow().clone();
                        if !selection.is_empty() {
                            self.state.event(WebViewEvent::ClipboardWrite(
                                ui_core::input::clipboard::ClipboardContent::Text(selection),
                            ));
                        }
                        if edit == WebViewEdit::Copy {
                            frame.copy();
                        } else {
                            frame.cut();
                        }
                    }
                    WebViewEdit::Paste => frame.paste(),
                    WebViewEdit::SelectAll => frame.select_all(),
                    WebViewEdit::Undo => frame.undo(),
                    WebViewEdit::Redo => frame.redo(),
                }
            }
            WebViewInput::Paste(text) => {
                let mut parameters = cef::dictionary_value_create().ok_or_else(|| {
                    WebViewError::Backend("CEF could not allocate paste parameters".into())
                })?;
                let key = CefString::from("text");
                let value = CefString::from(text.as_str());
                if parameters.set_string(Some(&key), Some(&value)) == 0 {
                    return Err(WebViewError::Backend(
                        "CEF could not set the paste text".into(),
                    ));
                }
                let method = CefString::from("Input.insertText");
                if host.execute_dev_tools_method(0, Some(&method), Some(&mut parameters)) == 0 {
                    return Err(WebViewError::Backend(
                        "CEF could not execute trusted text insertion".into(),
                    ));
                }
            }
            _ => return Err(WebViewError::Unsupported),
        }
        Ok(())
    }
    fn respond(&self, response: WebViewResponse) -> Result<(), WebViewError> {
        self.state.respond(response)
    }
    fn take_frame(&self) -> Option<WebViewFrame> {
        self.state.pixels.borrow_mut().take()
    }
    fn take_events(&self) -> Vec<WebViewEvent> {
        self.state.events.borrow_mut().drain()
    }
    fn poll_update(
        &self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), WebViewError>> {
        if self.state.pixels.borrow().is_some() || !self.state.events.borrow().is_empty() {
            return std::task::Poll::Ready(Ok(()));
        }
        if self.state.closed.get() {
            return std::task::Poll::Ready(Err(WebViewError::Closed));
        }
        *self.state.waiter.borrow_mut() = Some(context.waker().clone());
        std::task::Poll::Pending
    }
    fn close(&self) {
        self.state.close();
    }
}

fn string_list(values: Option<&mut CefStringList>) -> Vec<String> {
    values
        .map(|values| values.clone().into_iter().collect())
        .unwrap_or_default()
}

fn media_permission_names(bits: u32) -> Vec<String> {
    let known = [
        (
            MediaAccessPermissionTypes::DEVICE_AUDIO_CAPTURE.get_raw(),
            "audioCapture",
        ),
        (
            MediaAccessPermissionTypes::DEVICE_VIDEO_CAPTURE.get_raw(),
            "videoCapture",
        ),
        (
            MediaAccessPermissionTypes::DESKTOP_AUDIO_CAPTURE.get_raw(),
            "desktopAudioCapture",
        ),
        (
            MediaAccessPermissionTypes::DESKTOP_VIDEO_CAPTURE.get_raw(),
            "desktopVideoCapture",
        ),
    ];
    permission_bit_names(bits, &known)
}

fn permission_names(bits: u32) -> Vec<String> {
    let known = [
        (PermissionRequestTypes::AR_SESSION.get_raw(), "arSession"),
        (
            PermissionRequestTypes::CAMERA_PAN_TILT_ZOOM.get_raw(),
            "cameraPanTiltZoom",
        ),
        (PermissionRequestTypes::CAMERA_STREAM.get_raw(), "camera"),
        (PermissionRequestTypes::CLIPBOARD.get_raw(), "clipboard"),
        (PermissionRequestTypes::GEOLOCATION.get_raw(), "geolocation"),
        (PermissionRequestTypes::MIC_STREAM.get_raw(), "microphone"),
        (PermissionRequestTypes::MIDI_SYSEX.get_raw(), "midiSysex"),
        (
            PermissionRequestTypes::NOTIFICATIONS.get_raw(),
            "notifications",
        ),
        (
            PermissionRequestTypes::POINTER_LOCK.get_raw(),
            "pointerLock",
        ),
        (
            PermissionRequestTypes::STORAGE_ACCESS.get_raw(),
            "storageAccess",
        ),
        (
            PermissionRequestTypes::TOP_LEVEL_STORAGE_ACCESS.get_raw(),
            "topLevelStorageAccess",
        ),
    ];
    permission_bit_names(bits, &known)
}

fn permission_bit_names(bits: u32, known: &[(u32, &str)]) -> Vec<String> {
    let mut names: Vec<_> = known
        .iter()
        .filter(|(flag, _)| bits & *flag != 0)
        .map(|(_, name)| (*name).to_owned())
        .collect();
    let unknown = known
        .iter()
        .fold(bits, |remaining, (flag, _)| remaining & !*flag);
    if unknown != 0 {
        names.push(format!("unknown:0x{unknown:x}"));
    }
    names
}

fn cursor_shape(cursor: CursorType) -> ui_core::CursorShape {
    use ui_core::CursorShape;
    if cursor == CursorType::IBEAM || cursor == CursorType::VERTICALTEXT {
        CursorShape::Text
    } else if cursor == CursorType::HAND {
        CursorShape::PointingHand
    } else if cursor == CursorType::CROSS {
        CursorShape::Crosshair
    } else if cursor == CursorType::GRAB {
        CursorShape::Grab
    } else if cursor == CursorType::GRABBING {
        CursorShape::Grabbing
    } else if cursor == CursorType::MOVE {
        CursorShape::Move
    } else if cursor == CursorType::NOTALLOWED {
        CursorShape::NotAllowed
    } else if cursor == CursorType::COPY {
        CursorShape::Copy
    } else if cursor == CursorType::ALIAS {
        CursorShape::Alias
    } else if matches!(cursor, CursorType::NODROP | CursorType::DND_NONE) {
        CursorShape::NoDrop
    } else if matches!(
        cursor,
        CursorType::EASTRESIZE | CursorType::WESTRESIZE | CursorType::EASTWESTRESIZE
    ) {
        CursorShape::ResizeHorizontal
    } else if matches!(
        cursor,
        CursorType::NORTHRESIZE | CursorType::SOUTHRESIZE | CursorType::NORTHSOUTHRESIZE
    ) {
        CursorShape::ResizeVertical
    } else if matches!(
        cursor,
        CursorType::NORTHEASTRESIZE | CursorType::SOUTHWESTRESIZE
    ) {
        CursorShape::ResizeDiagonalUpRight
    } else if matches!(
        cursor,
        CursorType::NORTHWESTRESIZE | CursorType::SOUTHEASTRESIZE
    ) {
        CursorShape::ResizeDiagonalDownRight
    } else if cursor == CursorType::COLUMNRESIZE {
        CursorShape::ResizeColumn
    } else if cursor == CursorType::ROWRESIZE {
        CursorShape::ResizeRow
    } else if matches!(
        cursor,
        CursorType::MIDDLEPANNING
            | CursorType::EASTPANNING
            | CursorType::NORTHPANNING
            | CursorType::NORTHEASTPANNING
            | CursorType::NORTHWESTPANNING
            | CursorType::SOUTHPANNING
            | CursorType::SOUTHEASTPANNING
            | CursorType::SOUTHWESTPANNING
            | CursorType::WESTPANNING
            | CursorType::MIDDLE_PANNING_VERTICAL
            | CursorType::MIDDLE_PANNING_HORIZONTAL
    ) {
        CursorShape::AllScroll
    } else if cursor == CursorType::ZOOMIN {
        CursorShape::ZoomIn
    } else if cursor == CursorType::ZOOMOUT {
        CursorShape::ZoomOut
    } else {
        CursorShape::Arrow
    }
}

fn signed_pixels(value: f32) -> i32 {
    if !value.is_finite() || value <= i32::MIN as f32 {
        i32::MIN
    } else if value >= i32::MAX as f32 {
        i32::MAX
    } else {
        value.round() as i32
    }
}

fn popup_disposition(disposition: WindowOpenDisposition) -> PopupDisposition {
    if disposition == WindowOpenDisposition::CURRENT_TAB {
        PopupDisposition::CurrentTab
    } else if disposition == WindowOpenDisposition::SINGLETON_TAB {
        PopupDisposition::SingletonTab
    } else if disposition == WindowOpenDisposition::NEW_FOREGROUND_TAB {
        PopupDisposition::NewForegroundTab
    } else if disposition == WindowOpenDisposition::NEW_BACKGROUND_TAB {
        PopupDisposition::NewBackgroundTab
    } else if disposition == WindowOpenDisposition::NEW_POPUP {
        PopupDisposition::NewPopup
    } else if disposition == WindowOpenDisposition::NEW_WINDOW {
        PopupDisposition::NewWindow
    } else if disposition == WindowOpenDisposition::SAVE_TO_DISK {
        PopupDisposition::SaveToDisk
    } else if disposition == WindowOpenDisposition::OFF_THE_RECORD {
        PopupDisposition::OffTheRecord
    } else if disposition == WindowOpenDisposition::IGNORE_ACTION {
        PopupDisposition::IgnoreAction
    } else if disposition == WindowOpenDisposition::SWITCH_TO_TAB {
        PopupDisposition::SwitchToTab
    } else if disposition == WindowOpenDisposition::NEW_PICTURE_IN_PICTURE {
        PopupDisposition::NewPictureInPicture
    } else if disposition == WindowOpenDisposition::NEW_SPLIT_VIEW {
        PopupDisposition::NewSplitView
    } else {
        PopupDisposition::Unknown
    }
}

fn apply_ime(
    host: &mut BrowserHost,
    update: ui_core::input::ime::ImeUpdate,
) -> Result<(), WebViewError> {
    if update.delete.is_some() {
        return Err(WebViewError::Unsupported);
    }
    if let Some(text) = update.commit {
        host.ime_commit_text(Some(&text.as_str().into()), None, 0);
    }
    match update.preedit {
        Some(preedit) if !preedit.is_empty() => {
            let mut caret = preedit.cursor.min(preedit.text.len());
            while !preedit.text.is_char_boundary(caret) {
                caret -= 1;
            }
            let cursor = preedit.text[..caret].encode_utf16().count();
            let length = preedit.text.encode_utf16().count();
            let range = Range {
                from: 0,
                to: u32::try_from(length).map_err(|_| WebViewError::InvalidSize)?,
            };
            let underline = CompositionUnderline {
                range: range.clone(),
                color: 0xff44_66cc,
                thick: 1,
                style: CompositionUnderlineStyle::SOLID,
                ..Default::default()
            };
            let selection = Range {
                from: u32::try_from(cursor).map_err(|_| WebViewError::InvalidSize)?,
                to: u32::try_from(cursor).map_err(|_| WebViewError::InvalidSize)?,
            };
            host.ime_set_composition(
                Some(&preedit.text.as_str().into()),
                Some(&[underline]),
                None,
                Some(&selection),
            );
        }
        Some(_) => host.ime_cancel_composition(),
        None => {}
    }
    Ok(())
}

impl Drop for CefView {
    fn drop(&mut self) {
        self.state.close();
    }
}
