#![cfg_attr(not(all(target_os = "linux", feature = "runtime")), allow(dead_code))]

#[cfg(all(target_os = "linux", feature = "runtime"))]
mod runtime;

#[cfg(all(target_os = "linux", feature = "runtime"))]
pub use runtime::{WpeOptions, WpeWebViews};
