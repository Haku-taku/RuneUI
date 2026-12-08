//! The platform half of the loop: one connection, its surfaces, and the clipboard process-wide.
//!
//! `Host` decides when to wake and what to step; this backend owns the socket, polls it, and
//! turns a portable `ClipboardCopy` into the seat's selection.

use std::cell::RefCell;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ui_platform::clipboard::{ClipboardCopy, ClipboardKind};
use ui_platform::file_operation::FileOperator;
use ui_platform::host::{
    Backend, HostExtension, HostExtensionEntry, PresentationOptions, SurfaceHandle,
};
use ui_platform::hotkeys::{GlobalHotkeys, NoGlobalHotkeys};
use ui_platform::ipc::Channel;
use ui_platform::output::OutputInfo;
use ui_platform::session::SessionOptions;
use ui_platform::thumbnails::Thumbnailer;
use ui_platform::transfer::SelectionReader;
use ui_platform::tray::{Icon, TrayEvent, TrayHandle, TrayId};
use ui_platform::window::SurfaceSpec;
use ui_webview::{WebViewHost, WebViewService};

use crate::clipboard_host::ClipboardHost;
use crate::ipc::{ServerState, UnixChannel};
use crate::link::WaylandLink;
use crate::session::Presenter;
use crate::tray::{SniTrayIcon, TrayQueue};
use crate::window::WindowError;

#[derive(Clone, Copy, Debug)]
enum WebViewBackend {
    Auto,
    Wpe,
    Cef,
}

/// Surfaces and services on one compositor connection.
pub struct WaylandBackend {
    webviews: Option<Rc<dyn WebViewHost>>,
    webviews_opened: bool,
    link: WaylandLink,
    /// Absent when the compositor has no data-device manager.
    clipboard: Option<ClipboardHost>,
    /// The daemon's local channel, when one was opened.
    channel: Option<Rc<RefCell<ServerState>>>,
    cpu_presenter: bool,
    /// Opened on the first request: a command that never binds a chord should not open a bus
    /// session or start a reader thread.
    hotkeys: Option<Box<dyn GlobalHotkeys>>,
    /// Whether the one attempt to open them has happened.
    hotkeys_opened: bool,
    /// The counter any worker bumps to interrupt the wait: the portal reader for a
    /// hotkey, the job worker for a result, a tray click from the D-Bus thread. One
    /// descriptor serves all three.
    wake: Option<Arc<OwnedFd>>,
    /// What the tray objects reported; the loop drains it each turn.
    tray_events: TrayQueue,
}

/// Tells the loop that work finished elsewhere.
struct EventfdWaker(Arc<OwnedFd>);

impl ui_platform::jobs::Waker for EventfdWaker {
    fn wake(&self) {
        // A counter already above zero is still a wake; a failed write has nothing to fix.
        let _ = rustix::io::write(&*self.0, &1u64.to_ne_bytes());
    }
}

struct WebViewRuntime(Rc<dyn WebViewHost>);

impl HostExtension for WebViewRuntime {
    fn pump(&self) {
        self.0.pump();
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.0.next_deadline()
    }

    fn close_all(&self) {
        self.0.close_all();
    }

    fn is_idle(&self) -> bool {
        self.0.is_idle()
    }
}

impl WaylandBackend {
    /// Install a browser producer; the portable host owns pumping and shutdown.
    pub fn with_webviews(mut self, webviews: Rc<dyn WebViewHost>) -> Self {
        self.webviews = Some(webviews);
        self.webviews_opened = true;
        self
    }

    /// Connect to the compositor, taking the clipboard for the process.
    pub fn connect() -> Result<Self, WindowError> {
        run_cef_subprocess_if_requested()?;
        let link = WaylandLink::connect()?;
        let clipboard = ClipboardHost::connect(&link)?;
        // Without it jobs still run; the loop hears about them on its next turn, and
        // hotkeys fall back to NoGlobalHotkeys.
        let wake = rustix::event::eventfd(
            0,
            rustix::event::EventfdFlags::NONBLOCK | rustix::event::EventfdFlags::CLOEXEC,
        )
        .ok()
        .map(Arc::new);
        Ok(Self {
            webviews: None,
            webviews_opened: false,
            link,
            clipboard,
            channel: None,
            cpu_presenter: false,
            hotkeys: None,
            hotkeys_opened: false,
            wake,
            tray_events: Arc::new(std::sync::Mutex::new(Vec::new())),
        })
    }

    /// The browser service configured for this connection, if one opened.
    pub fn webviews(&mut self) -> Option<Rc<dyn WebViewHost>> {
        if !self.webviews_opened {
            self.webviews_opened = true;
            self.open_webviews();
        }
        self.webviews.clone()
    }

    fn open_webviews(&mut self) {
        let requested = match std::env::var("UI_WEBVIEW_BACKEND").as_deref() {
            Ok("auto") => WebViewBackend::Auto,
            Ok("wpe") => WebViewBackend::Wpe,
            Ok("cef") => WebViewBackend::Cef,
            Err(std::env::VarError::NotPresent) => WebViewBackend::Wpe,
            Ok(value) => {
                log::warn!("UI_WEBVIEW_BACKEND={value:?} is invalid; expected auto, wpe or cef");
                return;
            }
            Err(error) => {
                log::warn!("UI_WEBVIEW_BACKEND is not valid Unicode: {error}");
                return;
            }
        };
        let opened = match requested {
            WebViewBackend::Auto => self.open_wpe() || self.open_cef(),
            WebViewBackend::Wpe => self.open_wpe(),
            WebViewBackend::Cef => self.open_cef(),
        };
        if !opened {
            log::warn!(
                "no webview backend is available for {requested:?}; install wpewebkit or provide a CEF runtime"
            );
        }
    }

    #[cfg(feature = "webview-wpe")]
    fn open_wpe(&mut self) -> bool {
        let Some(wake) = <Self as Backend>::waker(self) else {
            log::warn!("WPE webviews unavailable: host wake descriptor is absent");
            return false;
        };
        match ui_webview_wpe::WpeOptions::discover()
            .and_then(|options| ui_webview_wpe::WpeWebViews::open(options, wake))
        {
            Ok(webviews) => {
                self.webviews = Some(webviews);
                true
            }
            Err(error) => {
                log::warn!("WPE webviews unavailable: {error}");
                false
            }
        }
    }

    #[cfg(not(feature = "webview-wpe"))]
    fn open_wpe(&mut self) -> bool {
        false
    }

    #[cfg(feature = "webview-cef")]
    fn open_cef(&mut self) -> bool {
        let Some(wake) = <Self as Backend>::waker(self) else {
            log::warn!("CEF webviews unavailable: host wake descriptor is absent");
            return false;
        };
        match ui_webview_cef::CefOptions::discover().and_then(|mut options| {
            if self.cpu_presenter {
                options.rendering = ui_webview_cef::CefRendering::Software;
            }
            #[cfg(not(feature = "gpu"))]
            {
                options.rendering = ui_webview_cef::CefRendering::Software;
            }
            ui_webview_cef::CefWebViews::open(options, wake)
        }) {
            Ok(webviews) => {
                self.webviews = Some(webviews);
                true
            }
            Err(error) => {
                log::warn!("CEF webviews unavailable: {error}");
                false
            }
        }
    }

    #[cfg(not(feature = "webview-cef"))]
    fn open_cef(&mut self) -> bool {
        false
    }

    /// Present every surface through the CPU rasterizer (no GPU needed).
    pub fn cpu_presenter(mut self, on: bool) -> Self {
        self.cpu_presenter = on;
        self
    }

    /// The connection, for platform-bound application code that binds its own protocols.
    pub fn link(&self) -> &WaylandLink {
        &self.link
    }

    pub fn has_clipboard(&self) -> bool {
        self.clipboard.is_some()
    }

    /// Open this platform's hotkey transport. The platform was fixed when this crate was
    /// built; which transport it has — the portal today, a compositor's own interface later —
    /// is decided here, once, because only the running desktop knows.
    fn open_hotkeys(&mut self) {
        self.hotkeys_opened = true;
        #[cfg(feature = "global-hotkeys")]
        {
            let Some(wake) = self.wake.clone() else {
                self.hotkeys = Some(Box::new(NoGlobalHotkeys));
                return;
            };
            self.hotkeys = Some(match crate::PortalHotkeys::with_wake(wake) {
                Ok(hotkeys) => Box::new(hotkeys),
                // No portal, or a desktop that refuses it: the app gets `Unsupported` from
                // every registration instead of a silently missing feature.
                Err(_) => Box::new(NoGlobalHotkeys),
            });
        }
        #[cfg(not(feature = "global-hotkeys"))]
        {
            self.hotkeys = Some(Box::new(NoGlobalHotkeys));
        }
    }
}

#[cfg(feature = "webview-cef")]
fn run_cef_subprocess_if_requested() -> Result<(), WindowError> {
    match ui_webview_cef::execute_subprocess_if_requested()
        .map_err(|error| WindowError::Protocol(format!("CEF subprocess: {error}")))?
    {
        Some(code) => std::process::exit(code),
        None => Ok(()),
    }
}

#[cfg(not(feature = "webview-cef"))]
fn run_cef_subprocess_if_requested() -> Result<(), WindowError> {
    Ok(())
}

impl Backend for WaylandBackend {
    fn extensions(&mut self) -> Vec<HostExtensionEntry> {
        let Some(webviews) = self.webviews() else {
            return Vec::new();
        };
        let service = Rc::new(WebViewService::new(Rc::clone(&webviews)));
        let lifecycle = Rc::new(WebViewRuntime(webviews));
        vec![HostExtensionEntry::with_service(service, lifecycle)]
    }

    fn capabilities(&self) -> ui_platform::app::Capabilities {
        ui_platform::app::Capabilities {
            popup: true,
            panel_window: true,
            dialog: true,
            layer: true,
            tray: true,
            hotkeys: cfg!(feature = "global-hotkeys"),
            // The desktop's own file context menu is a Windows capability; Wayland has no
            // protocol for one.
            shell_menu: false,
            chooser: true,
            thumbnails: true,
            file_icons: true,
            listings: true,
            file_operations: true,
            searches: true,
            watches: true,
            volumes: false,
            reduced_motion: None,
            refresh_hz: None,
        }
    }

    fn open(
        &mut self,
        spec: SurfaceSpec,
        options: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        let mut presenter = Presenter::open_on(
            &self.link,
            SessionOptions {
                surface: spec,
                uncapped: options.uncapped,
                cpu_presenter: self.cpu_presenter || options.cpu_presenter,
            },
        )?;
        // The portal chooser answers on its own thread; the eventfd is the only thing that
        // can end a wait with the compositor idle.
        presenter.set_wake(self.wake.clone());
        Ok(Box::new(presenter))
    }

    fn set_clipboard_copy(&mut self, copy: ClipboardCopy) -> bool {
        // There is no primary-selection protocol here; the engine's copies are the clipboard.
        if copy.kind != ClipboardKind::Selection {
            return false;
        }
        let Some(host) = self.clipboard.as_mut() else {
            return false;
        };
        host.set_selection(copy.content, copy.serial)
    }

    fn serve_clipboard(&mut self) -> Result<(), String> {
        let Some(host) = self.clipboard.as_mut() else {
            return Ok(());
        };
        host.service()
            .map_err(|error| format!("clipboard: {error}"))
    }

    fn selection_reader(&mut self) -> Option<&mut (dyn SelectionReader + 'static)> {
        self.clipboard.as_mut().map(|host| host as _)
    }

    fn next_deadline(&self) -> Option<std::time::Instant> {
        self.clipboard.as_ref().and_then(|host| host.deadline())
    }

    fn outputs(&mut self) -> Vec<OutputInfo> {
        self.link.outputs()
    }

    fn thumbnails(&mut self) -> Option<Box<dyn Thumbnailer>> {
        Some(Box::new(crate::thumbnails::DesktopThumbnailer::new()))
    }

    /// The desktop's icon theme, when the app asked for it: reading one means rendering
    /// SVG, which a build with no picker should not link.
    fn file_icons(&mut self) -> Option<Box<dyn ui_platform::file_icons::FileIconProvider>> {
        #[cfg(feature = "file-icons")]
        {
            Some(Box::new(ui_icon_theme::IconTheme::new()))
        }
        #[cfg(not(feature = "file-icons"))]
        {
            None
        }
    }

    /// The filesystem is the process's own: a directory reads the same on every backend in
    /// this workspace, so the provider is `std::fs` rather than a Wayland object.
    fn file_listing(&mut self) -> Option<Box<dyn ui_platform::listing::DirectoryLister>> {
        Some(Box::new(ui_platform::listing::FsDirectoryLister::dotfiles()))
    }

    fn file_operator(&mut self) -> Option<Box<dyn FileOperator>> {
        Some(Box::new(crate::file_operation::UnixOperator))
    }

    /// The same walk and the same dotfile rule, one directory at a time.
    fn file_search(&mut self) -> Option<Box<dyn ui_platform::search::DirectorySearcher>> {
        Some(Box::new(
            ui_platform::search::FsDirectorySearcher::dotfiles(),
        ))
    }

    fn file_watch(&mut self) -> Option<Box<dyn ui_platform::watch::DirectoryWatcher>> {
        Some(Box::new(crate::watch::InotifyWatcher))
    }

    fn places(&mut self) -> Vec<ui_platform::places::Place> {
        crate::listing::places()
    }

    /// The portal's `org.freedesktop.appearance` setting; the host polls it and wakes the
    /// windows, so a scheme change reaches an idle one.
    fn theme_watcher(&mut self) -> Option<Box<dyn ui_platform::theme::ThemeWatcher>> {
        Some(Box::new(crate::PortalThemeWatcher::new()))
    }

    fn devices(&mut self) -> Vec<ui_platform::places::Device> {
        crate::listing::devices()
    }

    fn waker(&mut self) -> Option<Arc<dyn ui_platform::jobs::Waker>> {
        self.wake
            .as_ref()
            .map(|fd| Arc::new(EventfdWaker(Arc::clone(fd))) as Arc<dyn ui_platform::jobs::Waker>)
    }

    fn listen(&mut self, address: &str) -> Result<Box<dyn Channel>, String> {
        let state = crate::ipc::open(address)?;
        self.channel = Some(Rc::clone(&state));
        Ok(Box::new(UnixChannel::new(state)))
    }

    fn hotkeys(&mut self) -> Option<&mut (dyn GlobalHotkeys + 'static)> {
        if !self.hotkeys_opened {
            self.open_hotkeys();
        }
        self.hotkeys.as_deref_mut()
    }

    fn create_tray(&mut self, id: TrayId, icon: Icon) -> Result<Box<dyn TrayHandle>, String> {
        // The panel calls the D-Bus objects on zbus's thread; the wake descriptor is how a
        // click reaches this loop, which drains the queue on its own turn.
        let waker = self.waker();
        let tray = SniTrayIcon::create(id, icon, Arc::clone(&self.tray_events), waker)?;
        Ok(Box::new(tray))
    }

    fn tray_events(&mut self) -> Vec<(TrayId, TrayEvent)> {
        let mut events = self.tray_events.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *events)
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        let conn = self.link.connection();
        // The daemon's command channel joins the same wait: a client's request must wake the
        // loop exactly as input does.
        let channel = self.channel.as_ref().map(|state| state.borrow());
        let mut channel_fds: Vec<BorrowedFd<'_>> = Vec::new();
        if let Some(state) = &channel {
            state.fds(&mut channel_fds);
        }
        let deadline = timeout.map(|t| rustix::event::Timespec {
            tv_sec: t.as_secs() as i64,
            tv_nsec: t.subsec_nanos() as i64,
        });
        // A paste's answer and a drop's payload arrive down pipes, not the socket; a pipe
        // becoming readable must wake this wait as input does. The seat borrows them for
        // the whole call, so none can close under the poll, and the descriptor table is
        // built inside that borrow for the same reason.
        let seat = self.link.shared_seat();
        let polled = seat.with_pipe_fds(|pipes| {
            // Only reads wake the connection: a socket that becomes writable with nothing
            // queued would wake the loop for no event.
            let mut fds = vec![rustix::event::PollFd::from_borrowed_fd(
                conn.as_fd(),
                rustix::event::PollFlags::IN,
            )];
            if let Some(host) = &self.clipboard {
                for (fd, write) in host.fds() {
                    let want = if write {
                        rustix::event::PollFlags::OUT
                    } else {
                        rustix::event::PollFlags::IN
                    };
                    fds.push(rustix::event::PollFd::from_borrowed_fd(fd, want));
                }
            }
            for fd in &channel_fds {
                fds.push(rustix::event::PollFd::from_borrowed_fd(
                    *fd,
                    rustix::event::PollFlags::IN,
                ));
            }
            // A hotkey or a finished job arrives on another thread, not this connection:
            // its counter is the only thing that can wake this wait for one.
            if let Some(wake) = &self.wake {
                fds.push(rustix::event::PollFd::from_borrowed_fd(
                    wake.as_fd(),
                    rustix::event::PollFlags::IN,
                ));
            }
            for (fd, write) in pipes {
                let want = if *write {
                    rustix::event::PollFlags::OUT
                } else {
                    rustix::event::PollFlags::IN
                };
                fds.push(rustix::event::PollFd::from_borrowed_fd(*fd, want));
            }
            rustix::event::poll(&mut fds, deadline.as_ref())
        });
        match polled {
            Ok(_) => {}
            // A signal is a wake, not a failure: the loop simply takes its turn.
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(format!("poll: {error}")),
        }
        // Clearing the counter is the whole job: the activations themselves are in the
        // portal's mailbox and the results in the job slots, both drained elsewhere.
        if let Some(wake) = &self.wake {
            let mut count = [0u8; 8];
            let _ = rustix::io::read(&**wake, &mut count);
        }
        // The bytes stay in the socket: each surface's step reads and dispatches its own
        // queue, so one wait serves every surface without a second reader.
        Ok(())
    }

    fn flush(&mut self) {
        let _ = self.link.connection().flush();
    }
}
