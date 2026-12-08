//! Browser ownership and input, independent of the browser engine and its frame carrier.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use ui_core::foundation::collections::FastMap;
use ui_core::foundation::colour::ContentColour;
use ui_core::foundation::geom::Point;
use ui_core::menu::{MenuItem, MenuRow};
use ui_core::render::draw::{ImageEntry, ImageSource, Sampling};

mod element;
pub use element::WebViewElement;

/// An identity allocated by a provider, valid until its view closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WebViewId(pub u64);

/// The host surface a visual browser must attach to.
///
/// Pixel and texture providers may leave this absent. Native visual providers use it to
/// resolve the backend's window-scoped composition host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WebViewSurfaceId(pub u64);

/// A logical viewport rectangle in its host surface and physical pixels per logical unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WebViewViewport {
    pub x: f32,
    pub y: f32,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

impl WebViewViewport {
    pub fn validate(self) -> Result<Self, WebViewError> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || self.width == 0
            || self.height == 0
            || !self.scale.is_finite()
            || self.scale <= 0.0
        {
            return Err(WebViewError::InvalidSize);
        }
        let right = f64::from(self.x) + f64::from(self.width) * f64::from(self.scale);
        let bottom = f64::from(self.y) + f64::from(self.height) * f64::from(self.scale);
        let width = f64::from(self.width) * f64::from(self.scale);
        let height = f64::from(self.height) * f64::from(self.scale);
        if self.x < i32::MIN as f32
            || self.y < i32::MIN as f32
            || right > f64::from(i32::MAX)
            || bottom > f64::from(i32::MAX)
            || self.width > i32::MAX as u32
            || self.height > i32::MAX as u32
            || width > f64::from(i32::MAX)
            || height > f64::from(i32::MAX)
        {
            return Err(WebViewError::InvalidSize);
        }
        Ok(self)
    }
}

#[derive(Clone, Debug)]
pub struct WebViewOptions {
    pub url: String,
    pub viewport: WebViewViewport,
    pub surface: Option<WebViewSurfaceId>,
}

/// A browser-local rectangle in logical view units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WebViewRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Carriers a provider can produce. Native visuals need placement, not pixel input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WebViewCarrier {
    Pixels,
    Texture,
    Visual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardDelivery {
    Forwarded,
    NativeFocus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardCapabilities {
    pub delivery: KeyboardDelivery,
    pub named_keys: bool,
    pub committed_text: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusCapabilities {
    pub reports_page_focus: bool,
    pub engine_handoff: bool,
    pub pointer_lock: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImeCapabilities {
    pub delivery: KeyboardDelivery,
    pub preedit: bool,
    pub delete_surrounding: bool,
    pub surrounding_text: bool,
    pub purpose_and_hints: bool,
    pub caret_geometry: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorCapabilities {
    pub named_shapes: bool,
    pub custom_images: bool,
    pub hidden: bool,
}

/// The page cursor requested through the pointer seat.
///
/// Custom image dimensions and hotspots are physical pixels captured at `scale`.
/// Converting to logical units is the presentation backend's responsibility.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum WebViewCursor {
    Shape(ui_core::CursorShape),
    Hidden,
    Custom(WebViewCursorImage),
}

impl WebViewCursor {
    pub fn validate(&self) -> Result<(), WebViewError> {
        match self {
            Self::Shape(_) | Self::Hidden => Ok(()),
            Self::Custom(image) => image.validate(),
        }
    }
}

impl From<ui_core::CursorShape> for WebViewCursor {
    fn from(shape: ui_core::CursorShape) -> Self {
        Self::Shape(shape)
    }
}

/// One owned, top-down, straight-alpha RGBA8 page cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct WebViewCursorImage {
    pub width: u32,
    pub height: u32,
    pub hotspot_x: u32,
    pub hotspot_y: u32,
    pub scale: f32,
    pub rgba: Arc<Vec<u8>>,
}

impl WebViewCursorImage {
    pub fn validate(&self) -> Result<(), WebViewError> {
        let expected = self
            .width
            .checked_mul(self.height)
            .and_then(|pixels| pixels.checked_mul(4))
            .map(usize::try_from)
            .transpose()
            .map_err(|_| WebViewError::Backend("webview cursor is too large".into()))?;
        if self.width == 0
            || self.height == 0
            || self.width > 1024
            || self.height > 1024
            || expected != Some(self.rgba.len())
            || self.hotspot_x >= self.width
            || self.hotspot_y >= self.height
            || !self.scale.is_finite()
            || self.scale <= 0.0
        {
            return Err(WebViewError::Backend("invalid webview cursor image".into()));
        }
        Ok(())
    }

    /// Copy callback-scoped premultiplied BGRA pixels into the portable cursor domain.
    pub fn from_premultiplied_bgra(
        width: u32,
        height: u32,
        hotspot_x: u32,
        hotspot_y: u32,
        scale: f32,
        stride: usize,
        bgra: &[u8],
    ) -> Result<Self, WebViewError> {
        let row_bytes = usize::try_from(width)
            .ok()
            .and_then(|width| width.checked_mul(4))
            .ok_or_else(|| WebViewError::Backend("webview cursor is too large".into()))?;
        let height = usize::try_from(height)
            .map_err(|_| WebViewError::Backend("webview cursor is too large".into()))?;
        let expected = row_bytes
            .checked_mul(height)
            .ok_or_else(|| WebViewError::Backend("webview cursor is too large".into()))?;
        if width == 0
            || height == 0
            || stride < row_bytes
            || bgra.len() < expected
            || (height > 1 && bgra.len() < stride.saturating_mul(height - 1) + row_bytes)
        {
            return Err(WebViewError::Backend(
                "invalid webview cursor buffer".into(),
            ));
        }
        let mut rgba = Vec::with_capacity(expected);
        for row in bgra.chunks(stride).take(height) {
            let row = row
                .get(..row_bytes)
                .ok_or_else(|| WebViewError::Backend("invalid webview cursor row".into()))?;
            for pixel in row.as_chunks::<4>().0 {
                let [blue, green, red, alpha] = pixel;
                let alpha = u32::from(*alpha);
                rgba.push(
                    (u32::from(*red) * 255 + alpha / 2)
                        .checked_div(alpha)
                        .unwrap_or(0)
                        .min(255) as u8,
                );
                rgba.push(
                    (u32::from(*green) * 255 + alpha / 2)
                        .checked_div(alpha)
                        .unwrap_or(0)
                        .min(255) as u8,
                );
                rgba.push(
                    (u32::from(*blue) * 255 + alpha / 2)
                        .checked_div(alpha)
                        .unwrap_or(0)
                        .min(255) as u8,
                );
                rgba.push(alpha as u8);
            }
        }
        let cursor = Self {
            width,
            height: height as u32,
            hotspot_x,
            hotspot_y,
            scale,
            rgba: Arc::new(rgba),
        };
        cursor.validate()?;
        Ok(cursor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardCapabilities {
    pub read_text: bool,
    pub write_text: bool,
    pub read_bytes: bool,
    pub write_bytes: bool,
    pub change_count: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragDropCapabilities {
    pub page_source: bool,
    pub page_target: bool,
    pub custom_image: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DialogCapabilities {
    pub javascript: bool,
    pub file_chooser: bool,
    pub permissions: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessibilityCapabilities {
    pub tree: bool,
    pub geometry: bool,
    pub focus: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CookieCapabilities {
    pub read: bool,
    pub named_read: bool,
    pub write: bool,
    pub clear: bool,
    pub clear_all: bool,
    pub http_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookieSameSite {
    NoRestriction,
    Lax,
    Strict,
}

/// One cookie exchanged through the provider's profile-scoped cookie store.
///
/// `http_only` controls JavaScript visibility in the page. The host API can read and write
/// these cookies so an authenticated session can publish a credential to trusted host code.
#[derive(Clone, PartialEq, Eq)]
pub struct WebViewCookie {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<CookieSameSite>,
    pub expires: Option<SystemTime>,
}

impl std::fmt::Debug for WebViewCookie {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WebViewCookie")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .field("domain", &self.domain)
            .field("path", &self.path)
            .field("secure", &self.secure)
            .field("http_only", &self.http_only)
            .field("same_site", &self.same_site)
            .field("expires", &self.expires)
            .finish()
    }
}

impl WebViewCookie {
    pub fn validate(&self) -> Result<(), WebViewError> {
        if !valid_cookie_name(&self.name) {
            return Err(WebViewError::Backend("invalid cookie name".into()));
        }
        if self
            .value
            .bytes()
            .any(|byte| byte < 0x20 || byte == 0x7f || byte == b';')
        {
            return Err(WebViewError::Backend("invalid cookie value".into()));
        }
        if self.domain.as_deref().is_some_and(|domain| {
            domain.is_empty()
                || domain.contains(['/', ':'])
                || domain.starts_with('.')
                || domain.bytes().any(|byte| byte.is_ascii_whitespace())
        }) {
            return Err(WebViewError::Backend("invalid cookie domain".into()));
        }
        if self
            .path
            .as_deref()
            .is_some_and(|path| !path.starts_with('/'))
        {
            return Err(WebViewError::Backend("invalid cookie path".into()));
        }
        Ok(())
    }
}

/// A URL-visible cookie query, optionally narrowed to one cookie name.
///
/// A named read can still return multiple cookies when the same name exists on different
/// domains or paths. The filter reduces credential exposure to the named cookie only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieFilter {
    pub url: String,
    pub name: Option<String>,
}

impl CookieFilter {
    pub fn validate(&self) -> Result<(), WebViewError> {
        validate_cookie_url(&self.url)?;
        if self
            .name
            .as_deref()
            .is_some_and(|name| !valid_cookie_name(name))
        {
            return Err(WebViewError::Backend("invalid cookie name".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieSetRequest {
    pub url: String,
    pub cookie: WebViewCookie,
}

impl CookieSetRequest {
    pub fn validate(&self) -> Result<(), WebViewError> {
        validate_cookie_url(&self.url)?;
        self.cookie.validate()
    }
}

fn valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte > 0x20
                && byte < 0x7f
                && !matches!(
                    byte,
                    b'(' | b')'
                        | b'<'
                        | b'>'
                        | b'@'
                        | b','
                        | b';'
                        | b':'
                        | b'\\'
                        | b'"'
                        | b'/'
                        | b'['
                        | b']'
                        | b'?'
                        | b'='
                        | b'{'
                        | b'}'
                )
        })
}

fn validate_cookie_url(url: &str) -> Result<(), WebViewError> {
    let Some((scheme, rest)) = url.split_once(':') else {
        return Err(WebViewError::Backend("cookie URL has no scheme".into()));
    };
    let mut scheme_bytes = scheme.bytes();
    let valid_scheme = scheme_bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic())
        && scheme_bytes
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'));
    let authority = rest.strip_prefix("//").unwrap_or_default();
    if !valid_scheme || authority.is_empty() || authority.starts_with('/') {
        return Err(WebViewError::Backend("cookie URL must be absolute".into()));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebViewCapabilities {
    pub carrier: WebViewCarrier,
    pub keyboard: Option<KeyboardCapabilities>,
    pub focus: Option<FocusCapabilities>,
    pub ime: Option<ImeCapabilities>,
    pub cursor: Option<CursorCapabilities>,
    pub clipboard: Option<ClipboardCapabilities>,
    pub cookies: Option<CookieCapabilities>,
    pub drag_drop: Option<DragDropCapabilities>,
    pub dialogs: Option<DialogCapabilities>,
    pub accessibility: Option<AccessibilityCapabilities>,
}

/// An owned, tightly packed, top-down, straight-alpha RGBA sRGB frame.
#[derive(Clone, Debug)]
pub struct WebViewPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

impl WebViewPixels {
    /// Copy a callback-scoped, premultiplied BGRA buffer into the engine's alpha domain.
    pub fn from_premultiplied(width: u32, height: u32, bgra: &[u8]) -> Result<Self, WebViewError> {
        let length = (width as usize)
            .checked_mul(height as usize)
            .and_then(|area| area.checked_mul(4));
        if width == 0 || height == 0 || length != Some(bgra.len()) {
            return Err(WebViewError::Backend("invalid webview pixel buffer".into()));
        }
        let mut pixels = bgra.to_vec();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let [blue, green, red, alpha] = pixel;
            let alpha = u32::from(*alpha);
            for channel in [blue, green, red] {
                *channel = (u32::from(*channel) * 255 + alpha / 2)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
            pixel.swap(0, 2);
        }
        Ok(Self {
            width,
            height,
            rgba: Arc::new(pixels),
        })
    }

    /// Reuse an image slot; the new pixel allocation invalidates the renderer's cache.
    pub fn image(&self, image_id: u64) -> ImageEntry {
        ImageEntry {
            id: image_id,
            width: self.width,
            height: self.height,
            source: ImageSource::Pixels(Arc::clone(&self.rgba)),
            colour: ContentColour::SDR,
            sampling: Sampling::default(),
        }
    }
}

/// The producer keeps ownership of a non-pixel carrier until its frame is dropped.
/// Platform presenters downcast this object; portable code never extracts OS handles.
pub trait WebViewSurface: std::any::Any {
    fn as_any(&self) -> &dyn std::any::Any;
    /// A GPU carrier can join the ordinary image path without exposing native handles.
    fn image(&self, _image_id: u64) -> Option<ImageEntry> {
        None
    }
    /// A compositor carrier names the opaque visual the host places.
    fn visual(&self) -> Option<ui_core::ExternalVisualId> {
        None
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub enum WebViewFrame {
    Pixels(WebViewPixels),
    Texture(Rc<dyn WebViewSurface>),
    Visual(Rc<dyn WebViewSurface>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebViewError {
    Unavailable(String),
    InvalidSize,
    Closed,
    Unsupported,
    Backend(String),
}

impl std::fmt::Display for WebViewError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(reason) | Self::Backend(reason) => formatter.write_str(reason),
            Self::InvalidSize => formatter.write_str("invalid webview viewport or scale"),
            Self::Closed => formatter.write_str("webview is closed"),
            Self::Unsupported => formatter.write_str("webview operation is unsupported"),
        }
    }
}

impl std::error::Error for WebViewError {}

/// Correlates one browser callback with the application's eventual policy decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WebViewRequestId {
    pub view: WebViewId,
    pub serial: u64,
}

/// Correlates an application-initiated browser operation with its asynchronous completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WebViewOperationId {
    pub view: WebViewId,
    pub serial: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardRequest {
    pub user_gesture: bool,
    pub operation: ClipboardRequestOperation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClipboardRequestOperation {
    Read {
        formats: Vec<String>,
    },
    Write {
        content: ui_core::input::clipboard::ClipboardContent,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum JavascriptDialogKind {
    Alert,
    Confirm,
    Prompt,
    BeforeUnload,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavascriptDialogRequest {
    pub kind: JavascriptDialogKind,
    pub message: String,
    pub default_prompt: String,
    pub origin_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileChooserMode {
    Open,
    OpenMultiple,
    Save,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChooserRequest {
    pub mode: FileChooserMode,
    pub title: String,
    pub default_file_name: String,
    pub accept_types: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRequest {
    pub origin_url: String,
    pub permissions: Vec<String>,
}

/// A page request to create a new browsing context.
///
/// OSR providers suppress the native popup and publish this request so the host can
/// create another [`WebView`] with its own policy instead of receiving an unmanaged window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupRequest {
    pub url: String,
    pub target_frame_name: String,
    pub disposition: PopupDisposition,
    pub user_gesture: bool,
}

/// How a provider publishes a page context menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WebViewContextMenuMode {
    /// Let the browser draw its native menu.
    #[default]
    Native,
    /// Suppress the native menu and publish [`ContextMenuRequest`] to the host.
    Host,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PopupDisposition {
    CurrentTab,
    SingletonTab,
    NewForegroundTab,
    NewBackgroundTab,
    NewPopup,
    NewWindow,
    SaveToDisk,
    OffTheRecord,
    IgnoreAction,
    SwitchToTab,
    NewPictureInPicture,
    NewSplitView,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DialogRequest {
    Javascript(JavascriptDialogRequest),
    FileChooser(FileChooserRequest),
    Permission(PermissionRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointerLockRequest {
    pub origin_url: String,
}

/// An owned, tightly packed, top-down, straight-alpha RGBA8 drag image.
#[derive(Clone, Debug, PartialEq)]
pub struct WebViewDragImage {
    pub width: u32,
    pub height: u32,
    pub hotspot_x: u32,
    pub hotspot_y: u32,
    pub scale: f32,
    pub rgba: Arc<Vec<u8>>,
}

impl WebViewDragImage {
    /// Crop this image from straight-alpha RGBA pixels in GL readback row order.
    pub fn from_frame(
        frame_width: u32,
        frame_height: u32,
        rgba: &[u8],
        rect: ui_core::Rect,
        origin: ui_core::Point,
        scale: f32,
    ) -> Result<Option<Self>, WebViewError> {
        if frame_width == 0
            || frame_height == 0
            || !scale.is_finite()
            || scale <= 0.0
            || rgba.len() != (frame_width as usize) * (frame_height as usize) * 4
        {
            return Err(WebViewError::Backend(
                "invalid webview frame for drag image".into(),
            ));
        }
        let left = (rect.origin.x * scale).round() as i32;
        let top = (rect.origin.y * scale).round() as i32;
        let right = ((rect.origin.x + rect.size.w) * scale).round() as i32;
        let bottom = ((rect.origin.y + rect.size.h) * scale).round() as i32;
        let hotspot_x = ((origin.x - rect.origin.x) * scale).round() as i32;
        let hotspot_y = ((origin.y - rect.origin.y) * scale).round() as i32;
        let x0 = left.clamp(0, frame_width as i32) as u32;
        let y0 = top.clamp(0, frame_height as i32) as u32;
        let x1 = right.clamp(x0 as i32, frame_width as i32) as u32;
        let y1 = bottom.clamp(y0 as i32, frame_height as i32) as u32;
        let (width, height) = (x1 - x0, y1 - y0);
        if width == 0 || height == 0 || width > 1024 || height > 1024 {
            return Ok(None);
        }
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for row in y0..y1 {
            let start = (row * frame_width + x0) as usize * 4;
            let end = start + width as usize * 4;
            let source = rgba
                .get(start..end)
                .ok_or_else(|| WebViewError::Backend("drag crop exceeds frame".into()))?;
            pixels.extend_from_slice(source);
        }
        let image = Self {
            width,
            height,
            hotspot_x: (hotspot_x - x0 as i32).clamp(0, width as i32 - 1) as u32,
            hotspot_y: (hotspot_y - y0 as i32).clamp(0, height as i32 - 1) as u32,
            scale,
            rgba: Arc::new(pixels),
        };
        Ok(Some(image))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DragRequest {
    pub data: ui_core::input::dnd::DragData,
    /// The point where the page started the drag, in logical view units.
    pub origin: ui_core::Point,
    pub image: Option<WebViewDragImage>,
}

/// A page context menu whose position is in logical view-local units.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenuRequest {
    /// The browser view that emitted this callback.
    pub view: WebViewId,
    pub position: Point,
    pub items: Vec<MenuItem>,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum WebViewRequest {
    Clipboard(ClipboardRequest),
    ContextMenu(ContextMenuRequest),
    Dialog(DialogRequest),
    PointerLock(PointerLockRequest),
    Drag(DragRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum JavascriptDialogResponse {
    Accept,
    Cancel,
    Prompt(String),
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum WebViewResponseResult {
    ClipboardRead(Option<ui_core::input::clipboard::ClipboardContent>),
    ClipboardWrite(bool),
    ContextMenu(Option<ui_core::Id>),
    JavascriptDialog(JavascriptDialogResponse),
    FileChooser(Option<Vec<std::path::PathBuf>>),
    Permission(bool),
    PointerLock(bool),
    Drag(Option<ui_core::input::dnd::DropEffect>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebViewResponse {
    pub request: WebViewRequestId,
    pub result: WebViewResponseResult,
}

impl WebViewResponseResult {
    /// A provider checks this before invoking a callback whose type can no longer change.
    pub fn matches_request(&self, request: &WebViewRequest) -> bool {
        matches!(
            (self, request),
            (
                Self::ClipboardRead(_) | Self::ClipboardWrite(_),
                WebViewRequest::Clipboard(_)
            ) | (Self::ContextMenu(_), WebViewRequest::ContextMenu(_))
                | (
                    Self::JavascriptDialog(_),
                    WebViewRequest::Dialog(DialogRequest::Javascript(_))
                )
                | (
                    Self::FileChooser(_),
                    WebViewRequest::Dialog(DialogRequest::FileChooser(_))
                )
                | (
                    Self::Permission(_),
                    WebViewRequest::Dialog(DialogRequest::Permission(_))
                )
                | (Self::PointerLock(_), WebViewRequest::PointerLock(_))
                | (Self::Drag(_), WebViewRequest::Drag(_))
        )
    }

    fn is_valid_for(&self, request: &WebViewRequest) -> bool {
        match (self, request) {
            (Self::Drag(Some(effect)), WebViewRequest::Drag(request)) => {
                request.data.effects.contains(*effect)
            }
            (Self::ContextMenu(Some(id)), WebViewRequest::ContextMenu(request)) => {
                menu_item(request.items.iter(), *id)
            }
            (Self::ContextMenu(None), WebViewRequest::ContextMenu(_)) => true,
            _ => true,
        }
    }
}

fn menu_item<'a>(items: impl Iterator<Item = &'a MenuItem>, id: ui_core::Id) -> bool {
    items.into_iter().any(|item| {
        item.id == id && item.enabled && item.kind == MenuRow::Item
            || match &item.kind {
                MenuRow::Submenu(children) => menu_item(children.iter(), id),
                MenuRow::Item | MenuRow::Separator => false,
            }
    })
}

impl WebViewRequest {
    /// Build the safe cancellation response for a request the application will not grant.
    pub fn denied_response(&self, request: WebViewRequestId) -> WebViewResponse {
        WebViewResponse {
            request,
            result: self.denied_result(),
        }
    }

    fn denied_result(&self) -> WebViewResponseResult {
        match self {
            Self::Clipboard(ClipboardRequest {
                operation: ClipboardRequestOperation::Read { .. },
                ..
            }) => WebViewResponseResult::ClipboardRead(None),
            Self::Clipboard(ClipboardRequest {
                operation: ClipboardRequestOperation::Write { .. },
                ..
            }) => WebViewResponseResult::ClipboardWrite(false),
            Self::ContextMenu(_) => WebViewResponseResult::ContextMenu(None),
            Self::Dialog(DialogRequest::Javascript(_)) => {
                WebViewResponseResult::JavascriptDialog(JavascriptDialogResponse::Cancel)
            }
            Self::Dialog(DialogRequest::FileChooser(_)) => WebViewResponseResult::FileChooser(None),
            Self::Dialog(DialogRequest::Permission(_)) => WebViewResponseResult::Permission(false),
            Self::PointerLock(_) => WebViewResponseResult::PointerLock(false),
            Self::Drag(_) => WebViewResponseResult::Drag(None),
        }
    }
}

/// Pending callback requests for one view. Serial allocation and completion stay together so
/// stale and duplicate responses cannot reach a reused native callback slot.
pub struct PendingWebViewRequests {
    view: WebViewId,
    next_serial: u64,
    pending: FastMap<u64, WebViewRequest>,
}

impl PendingWebViewRequests {
    const CAPACITY: usize = 32;

    pub fn new(view: WebViewId) -> Self {
        Self {
            view,
            next_serial: 1,
            pending: FastMap::default(),
        }
    }

    pub fn issue(&mut self, request: WebViewRequest) -> Result<WebViewRequestId, WebViewError> {
        if self.pending.len() >= Self::CAPACITY {
            return Err(WebViewError::Backend(
                "too many pending webview requests".into(),
            ));
        }
        let serial = self.next_serial;
        let next = serial
            .checked_add(1)
            .ok_or_else(|| WebViewError::Backend("webview request identity exhausted".into()))?;
        self.pending.insert(serial, request);
        self.next_serial = next;
        Ok(WebViewRequestId {
            view: self.view,
            serial,
        })
    }

    pub fn complete(&mut self, response: &WebViewResponse) -> Result<WebViewRequest, WebViewError> {
        if response.request.view != self.view {
            return Err(WebViewError::Unsupported);
        }
        let request = self
            .pending
            .remove(&response.request.serial)
            .ok_or(WebViewError::Unsupported)?;
        if !response.result.matches_request(&request) || !response.result.is_valid_for(&request) {
            self.pending.insert(response.request.serial, request);
            return Err(WebViewError::Unsupported);
        }
        Ok(request)
    }

    pub fn cancel_all(&mut self) -> Vec<WebViewResponse> {
        let pending = std::mem::take(&mut self.pending);
        let mut responses: Vec<_> = pending
            .into_iter()
            .map(|(serial, request)| {
                request.denied_response(WebViewRequestId {
                    view: self.view,
                    serial,
                })
            })
            .collect();
        responses.sort_by_key(|response| response.request.serial);
        responses
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// Pending operations initiated by host code. The sequence rejects stale completions and bounds
/// outstanding work so provider callbacks cannot grow an unbounded native queue.
pub struct PendingWebViewOperations {
    view: WebViewId,
    next_serial: u64,
    pending: FastMap<u64, ()>,
}

impl PendingWebViewOperations {
    const CAPACITY: usize = 32;

    pub fn new(view: WebViewId) -> Self {
        Self {
            view,
            next_serial: 1,
            pending: FastMap::default(),
        }
    }

    pub fn issue(&mut self) -> Result<WebViewOperationId, WebViewError> {
        if self.pending.len() >= Self::CAPACITY {
            return Err(WebViewError::Backend(
                "too many pending webview operations".into(),
            ));
        }
        let serial = self.next_serial;
        let next = serial
            .checked_add(1)
            .ok_or_else(|| WebViewError::Backend("webview operation identity exhausted".into()))?;
        self.pending.insert(serial, ());
        self.next_serial = next;
        Ok(WebViewOperationId {
            view: self.view,
            serial,
        })
    }

    pub fn complete(&mut self, operation: WebViewOperationId) -> Result<(), WebViewError> {
        if operation.view != self.view {
            return Err(WebViewError::Unsupported);
        }
        self.pending
            .remove(&operation.serial)
            .ok_or(WebViewError::Unsupported)
    }

    pub fn cancel_all(&mut self) -> Vec<WebViewOperationId> {
        let pending = std::mem::take(&mut self.pending);
        let mut operations: Vec<_> = pending
            .into_keys()
            .map(|serial| WebViewOperationId {
                view: self.view,
                serial,
            })
            .collect();
        operations.sort_by_key(|operation| operation.serial);
        operations
    }
}

/// A bounded event lane that keeps callback ownership safe under sustained state churn.
pub struct WebViewEventQueue {
    events: VecDeque<WebViewEvent>,
    overflow: Option<WebViewError>,
    closed: bool,
}

impl WebViewEventQueue {
    /// Two slots stay reserved for one failure diagnostic and the terminal close event.
    const STATE_CAPACITY: usize = 62;

    pub fn new() -> Self {
        Self {
            events: VecDeque::new(),
            overflow: None,
            closed: false,
        }
    }

    pub fn push(&mut self, event: WebViewEvent) -> Result<(), WebViewError> {
        if self.closed || self.overflow.is_some() {
            return Err(WebViewError::Closed);
        }
        if matches!(event, WebViewEvent::Closed) {
            self.close();
            return Ok(());
        }
        if event.is_coalescible_state()
            && let Some(index) = self
                .events
                .iter()
                .rposition(|pending| pending.coalesces_with(&event))
        {
            self.events.remove(index);
        }
        if self.events.len() >= Self::STATE_CAPACITY {
            let error = WebViewError::Backend("webview event queue overflow".into());
            self.overflow = Some(error.clone());
            return Err(error);
        }
        self.events.push_back(event);
        Ok(())
    }

    /// Convert a fatal provider condition into a terminal event pair without dropping prior work.
    pub fn fail(&mut self, error: WebViewError) {
        if self.closed {
            return;
        }
        if self.overflow.is_none() {
            self.overflow = Some(error.clone());
        }
        self.events
            .push_back(WebViewEvent::ProcessFailed(error.to_string()));
        self.events.push_back(WebViewEvent::Closed);
        self.closed = true;
    }

    /// Publish the single terminal close event.
    pub fn close(&mut self) {
        if self.closed {
            return;
        }
        self.events.push_back(WebViewEvent::Closed);
        self.closed = true;
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn drain(&mut self) -> Vec<WebViewEvent> {
        self.events.drain(..).collect()
    }

    pub fn can_accept(&self) -> Result<(), WebViewError> {
        if self.closed || self.overflow.is_some() {
            Err(WebViewError::Closed)
        } else {
            Ok(())
        }
    }
}

impl Default for WebViewEventQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum WebViewEvent {
    Loading(bool),
    LoadFailed {
        url: String,
        reason: String,
    },
    ProcessFailed(String),
    PopupRequested(PopupRequest),
    /// The page reached its focus boundary and requests the adjacent native focus stop.
    FocusMoveRequested {
        next: bool,
    },
    /// The browser's composition caret moved. `None` retires the last range.
    ImeCaretChanged {
        rect: Option<WebViewRect>,
    },
    /// The document gained or lost editable focus. This does not move engine focus.
    PageFocusChanged {
        focused: bool,
    },
    /// The document's input purpose changed.
    ImePurposeChanged {
        purpose: ui_core::input::ime::ContentPurpose,
    },
    /// Text around the document caret, with byte offsets into it.
    ImeSurroundingChanged {
        surrounding: Option<(String, usize, usize)>,
    },
    /// The page acquired or released pointer lock.
    PointerLockChanged {
        locked: bool,
    },
    /// A named cursor requested by an existing provider.
    CursorChanged {
        shape: ui_core::CursorShape,
    },
    /// The cursor requested by the page. `Shape(Arrow)` restores the ordinary fallback.
    PageCursorChanged {
        cursor: WebViewCursor,
    },
    /// A page copy or cut produced text for the host clipboard.
    ClipboardWrite(ui_core::input::clipboard::ClipboardContent),
    /// A browser callback waits for one idempotent [`WebView::respond`] call.
    Requested {
        request: WebViewRequestId,
        body: WebViewRequest,
    },
    /// Completion for an operation initiated through [`WebView`].
    OperationCompleted {
        operation: WebViewOperationId,
        result: Result<WebViewOperationResult, WebViewError>,
    },
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WebViewOperationResult {
    Cookies(Vec<WebViewCookie>),
    CookieSet,
    CookiesCleared,
}

impl WebViewEvent {
    fn is_coalescible_state(&self) -> bool {
        matches!(
            self,
            Self::Loading(_)
                | Self::PageFocusChanged { .. }
                | Self::ImeCaretChanged { .. }
                | Self::ImePurposeChanged { .. }
                | Self::ImeSurroundingChanged { .. }
                | Self::PointerLockChanged { .. }
                | Self::CursorChanged { .. }
                | Self::PageCursorChanged { .. }
        )
    }

    fn coalesces_with(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Loading(_), Self::Loading(_))
                | (Self::PageFocusChanged { .. }, Self::PageFocusChanged { .. })
                | (Self::ImeCaretChanged { .. }, Self::ImeCaretChanged { .. })
                | (
                    Self::ImePurposeChanged { .. },
                    Self::ImePurposeChanged { .. }
                )
                | (
                    Self::ImeSurroundingChanged { .. },
                    Self::ImeSurroundingChanged { .. }
                )
                | (
                    Self::PointerLockChanged { .. },
                    Self::PointerLockChanged { .. }
                )
                | (Self::CursorChanged { .. }, Self::CursorChanged { .. })
                | (
                    Self::PageCursorChanged { .. },
                    Self::PageCursorChanged { .. }
                )
                | (Self::CursorChanged { .. }, Self::PageCursorChanged { .. })
                | (Self::PageCursorChanged { .. }, Self::CursorChanged { .. })
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WebViewModifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
    pub left_button: bool,
    pub middle_button: bool,
    pub right_button: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum WebViewButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebViewEdit {
    Copy,
    Cut,
    Paste,
    SelectAll,
    Undo,
    Redo,
}

/// Positions are view-local logical units. Named keys use the engine's portable
/// vocabulary; committed Unicode is separate from key delivery and IME.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum WebViewInput {
    /// End the pointer stream without synthesizing a click or drop.
    PointerCancelled,
    PointerMove {
        x: f32,
        y: f32,
        leave: bool,
        modifiers: WebViewModifiers,
    },
    /// Pointer-lock movement in logical pixels. Providers preserve it as device
    /// movement rather than turning it back into an absolute view position.
    PointerMotion {
        delta_x: f32,
        delta_y: f32,
        modifiers: WebViewModifiers,
    },
    PointerButton {
        x: f32,
        y: f32,
        button: WebViewButton,
        pressed: bool,
        clicks: u8,
        modifiers: WebViewModifiers,
    },
    /// Logical pixel deltas, positive toward the right and bottom of the document.
    /// `scroll` preserves native precision, phases, source and timestamp for the provider.
    Scroll {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        scroll: ui_core::input::scroll::ScrollInput,
        modifiers: WebViewModifiers,
    },
    Key {
        key: ui_core::Key,
        pressed: bool,
        modifiers: WebViewModifiers,
    },
    Text(String),
    Ime(ui_core::input::ime::ImeUpdate),
    /// Run a trusted editing command. Host paste text is installed before Paste.
    Edit(WebViewEdit),
    /// Paste through the browser so the page receives a trusted paste event.
    Paste(String),
    /// Start a drag whose payload came from a page's script bridge.
    StartDrag(DragRequest),
    /// An operating-system drag entered the page at view-local coordinates.
    DragEnter {
        x: f32,
        y: f32,
        types: Vec<String>,
        effect: ui_core::DropEffect,
    },
    /// The drag moved within the page.
    DragOver {
        x: f32,
        y: f32,
        effect: ui_core::DropEffect,
    },
    /// The drag left the page.
    DragLeave,
    /// The drag was released inside the page.
    Drop {
        x: f32,
        y: f32,
        data: ui_core::DragData,
        effect: ui_core::DropEffect,
    },
}

/// One UI-thread browser. Dropping the last handle requests asynchronous close.
pub trait WebView {
    fn id(&self) -> WebViewId;
    /// Input and carrier services available on this view.
    fn capabilities(&self) -> WebViewCapabilities;
    fn navigate(&self, url: &str) -> Result<(), WebViewError>;
    fn resize(&self, viewport: WebViewViewport) -> Result<(), WebViewError>;
    fn set_visible(&self, visible: bool) -> Result<(), WebViewError>;
    fn set_focus(&self, focused: bool) -> Result<(), WebViewError>;
    fn input(&self, input: WebViewInput) -> Result<(), WebViewError>;
    /// Replace the host shortcuts that take precedence over a native-focus page.
    ///
    /// Forwarded-key providers receive those shortcuts through [`input`](Self::input)
    /// and leave this at the default no-op.
    fn set_accelerator_chords(
        &self,
        _chords: &[ui_core::input::shortcut::KeyChord],
    ) -> Result<(), WebViewError> {
        Ok(())
    }
    /// Choose between the browser's native context menu and a host-rendered menu.
    fn set_context_menu_mode(&self, mode: WebViewContextMenuMode) -> Result<(), WebViewError> {
        if mode == WebViewContextMenuMode::Native {
            Ok(())
        } else {
            Err(WebViewError::Unsupported)
        }
    }
    /// Read cookies visible to an absolute URL from the provider's shared browser profile.
    fn read_cookies(&self, _url: &str) -> Result<WebViewOperationId, WebViewError> {
        Err(WebViewError::Unsupported)
    }
    /// Read cookies visible to a URL, optionally filtering by name before completion.
    ///
    /// Providers that support ordinary named reads override this method. The default keeps
    /// providers with URL-only cookie support usable for an unfiltered query.
    fn read_cookies_matching(
        &self,
        filter: CookieFilter,
    ) -> Result<WebViewOperationId, WebViewError> {
        filter.validate()?;
        if filter.name.is_some() {
            return Err(WebViewError::Unsupported);
        }
        self.read_cookies(&filter.url)
    }
    /// Create or update one cookie in the provider's shared browser profile.
    fn set_cookie(&self, _request: CookieSetRequest) -> Result<WebViewOperationId, WebViewError> {
        Err(WebViewError::Unsupported)
    }
    /// Clear one URL's cookies or the whole profile. `None` requires clear-all support.
    fn clear_cookies(
        &self,
        _filter: Option<CookieFilter>,
    ) -> Result<WebViewOperationId, WebViewError> {
        Err(WebViewError::Unsupported)
    }
    /// Complete one [`WebViewEvent::Requested`] callback. Unknown, stale and duplicate
    /// identifiers must fail without changing provider state.
    fn respond(&self, _response: WebViewResponse) -> Result<(), WebViewError> {
        Err(WebViewError::Unsupported)
    }
    /// Register one UI task waiting for a frame or event. Drain both after readiness;
    /// a later poll replaces the previous waiter. Closed and drained views return `Closed`.
    fn poll_update(
        &self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), WebViewError>>;
    /// Take only the newest frame; producers must not accumulate an unbounded queue.
    fn take_frame(&self) -> Option<WebViewFrame>;
    fn take_events(&self) -> Vec<WebViewEvent>;
    /// Idempotent; `Closed` arrives when callbacks can no longer refer to the view.
    fn close(&self);
}

/// A process-scoped, UI-thread service. The host pumps it before application work
/// and includes its deadline in the native wait. Implementations must not reenter it.
pub trait WebViewHost {
    fn capabilities(&self) -> WebViewCapabilities;
    fn create(&self, options: WebViewOptions) -> Result<Rc<dyn WebView>, WebViewError>;
    fn pump(&self);
    fn next_deadline(&self) -> Option<Instant>;
    /// Close every view before native windows and the browser runtime are destroyed.
    fn close_all(&self);
    fn is_idle(&self) -> bool;
}

/// The host-facing service entry registered for a [`WebViewHost`].
#[derive(Clone)]
pub struct WebViewService {
    host: Rc<dyn WebViewHost>,
}

impl WebViewService {
    pub fn new(host: Rc<dyn WebViewHost>) -> Self {
        Self { host }
    }

    pub fn host(&self) -> Rc<dyn WebViewHost> {
        Rc::clone(&self.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_pixels_are_owned_and_unpremultiplied_before_image_upload() {
        let mut callback = vec![17, 31, 63, 0, 16, 32, 64, 128, 21, 42, 84, 255];
        let frame = WebViewPixels::from_premultiplied(3, 1, &callback).unwrap();
        callback.fill(255);
        assert_eq!(*frame.rgba, [0, 0, 0, 0, 128, 64, 32, 128, 84, 42, 21, 255]);
        assert!(WebViewPixels::from_premultiplied(3, 2, &callback).is_err());
    }
}
