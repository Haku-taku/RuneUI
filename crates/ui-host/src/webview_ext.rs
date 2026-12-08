//! Typed access to the optional WebView host service.

use std::rc::Rc;

use ui_platform::app::{AppCtx, WindowCtx};
use ui_platform::application::{AppCx, WindowCx};
use ui_platform::host::SurfaceId;
use ui_webview::{WebViewHost, WebViewService, WebViewSurfaceId};

/// Looks up the WebView service installed as a host extension.
pub trait WebViewHostExt {
    fn webviews(&self) -> Option<Rc<dyn WebViewHost>>;
}

/// The host surface a visual browser must attach to.
pub trait WebViewSurfaceExt {
    fn webview_surface(&self) -> WebViewSurfaceId;
}

impl WebViewHostExt for AppCtx {
    fn webviews(&self) -> Option<Rc<dyn WebViewHost>> {
        self.extension::<WebViewService>()
            .map(|service| service.host())
    }
}

impl WebViewHostExt for WindowCtx {
    fn webviews(&self) -> Option<Rc<dyn WebViewHost>> {
        self.extension::<WebViewService>()
            .map(|service| service.host())
    }
}

impl WebViewHostExt for AppCx<'_> {
    fn webviews(&self) -> Option<Rc<dyn WebViewHost>> {
        self.extension::<WebViewService>()
            .map(|service| service.host())
    }
}

impl WebViewHostExt for WindowCx<'_> {
    fn webviews(&self) -> Option<Rc<dyn WebViewHost>> {
        self.extension::<WebViewService>()
            .map(|service| service.host())
    }
}

impl WebViewSurfaceExt for WindowCx<'_> {
    fn webview_surface(&self) -> WebViewSurfaceId {
        WebViewSurfaceId(SurfaceId::from_window(self.id()).value())
    }
}
