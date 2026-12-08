# WPE WebKit WebViews

`ui-webview-wpe` is the Linux off-screen implementation of `ui-webview`. It
uses WPEPlatform's headless display and imports each rendered dma-buf into the
engine's ordinary external-image path. It does not depend on `ui-platform`.

## Requirements

The provider targets WPE WebKit 2.54 and later. On Arch Linux the system
package is `wpewebkit`; it supplies the headers, `pkg-config` files, shared
library, injected bundle and the `WPEWebProcess`, `WPENetworkProcess` and
`WPEGPUProcess` helpers.

The normal build discovers the installed runtime with `pkg-config`. For an
extracted package sysroot, set `WPE_WEBKIT_ROOT` to the directory containing
`usr/include` and `usr/lib`.

```sh
pacman -S wpewebkit
cargo build --release -p ui-host
```

## Runtime

Applications request the registered WebView service through
`WebViewHostExt::webviews()`; they do not search for WPE files or start
helpers. The framework records the helper directory during the build and sets
`WEBKIT_INJECTED_BUNDLE_PATH` before the first view when the variable is absent.
A relocatable development sysroot can override discovery with
`UI_WEBVIEW_WPE_ROOT`.

The Linux host enables WPE by default:

| Value | Behavior |
| --- | --- |
| unset | `wpe` |
| `wpe` | Require WPE |

```sh
cargo run --release -p ui-widgets --example gallery
```

WPE is the default when `UI_WEBVIEW_BACKEND` is unset. It uses the
distribution-owned WebKit process model and does not ship or inspect a Chromium
runtime.

Persistent browser data is isolated by executable below
`$XDG_DATA_HOME/ui/webview-wpe/<executable>` and
`$XDG_CACHE_HOME/ui/webview-wpe/<executable>`, with the standard `$HOME`
fallbacks. `UI_WEBVIEW_WPE_DATA` and `UI_WEBVIEW_WPE_CACHE` select explicit
directories for deployments that intentionally share or relocate the profile.

## Contract

The provider supports navigation, logical viewport size and scale, visibility,
focus, pointer buttons and movement, normalized wheel precision/phase input,
named and Unicode keys, committed text, editing commands, IME composition and
surrounding state, editable page focus and page-boundary handoff, exact named,
hidden and custom cursor capture, pointer lock, text copy/cut writes, trusted
text paste, profile cookies, loading/failure events, popup blocking and
asynchronous close. Frames retain an owned GPU copy after the callback-scoped
WPE buffer is released.

IME and clipboard calls release-compile against WPE WebKit 2.54. Copy/cut now
tracks the clipboard change count and local text content instead of connecting
to the non-signal `changed` virtual method. The WebKit command and its
copy-or-cut role are selected together in the C shim, avoiding a second spelling
contract in Rust. Native host paste timing and non-text clipboard formats still
need acceptance. Accessibility, multiple dma-buf planes and frames that do not
expose dma-buf storage are unsupported. Named, hidden and custom cursor pixels
are retained in portable form. On Wayland, the native cursor seat publishes the
image through `wl_pointer.set_cursor`; Win32 publishes WebView2's named and
hidden cursors and keeps a named fallback for custom images, which WebView2
cannot expose as pixels.

## Cookies

`WebView::read_cookies(url)` reads cookies visible to an absolute URL from the
persistent network session. `read_cookies_matching(CookieFilter { url, name })`
filters the provider result before event delivery, so a login-token flow does
not need to receive every cookie for the URL. The network session configures
the cookie manager's SQLite storage explicitly; a persistent website-data
manager alone is not enough to retain cookies. `set_cookie` creates or updates
one cookie and `clear_cookies(Some(filter))` clears URL/name scope.
`clear_cookies(None)` clears the profile when
`CookieCapabilities::clear_all` is true. `CookieCapabilities::named_read`
reports whether `read_cookies_matching` supports a name filter. Every call returns a
`WebViewOperationId`; take the matching `WebViewEvent::OperationCompleted`
from the mounted view or event callback.

Cookies with `HttpOnly` remain visible to trusted host code and unavailable to
page JavaScript. Applications must still treat the value as a credential;
framework `Debug` output redacts it. The gallery's WebView page exposes
write/read/clear controls for this contract. Native first-process write and
second-process read remain user acceptance work.
