//! CEF stays behind this optional platform boundary; default builds link no browser.

#[cfg(target_os = "linux")]
pub mod assets;
#[cfg(all(target_os = "linux", feature = "runtime"))]
mod runtime;
#[cfg(target_os = "linux")]
mod runtime_manifest;
#[cfg(all(target_os = "linux", feature = "runtime"))]
pub use runtime::{
    CefOptions, CefRendering, CefWebViews, execute_subprocess, execute_subprocess_if_requested,
};
