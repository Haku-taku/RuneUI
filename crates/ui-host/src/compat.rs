//! Compatibility entry points for the per-window author protocol.
//!
//! New applications launch a retained root factory through [`super::launch`]. This module
//! keeps the older process `App` callers running while their content migrates; membership
//! here is a retirement marker, not a second supported authoring model.

pub use ui_platform::app::{App, AppCtx, Root, WindowCtx};

use ui_platform::app::AppOptions;

/// Run a process-level compatibility `App` on this target's backend.
pub fn run<Process: App + 'static>(
    options: AppOptions,
    launch: impl FnOnce(&mut AppCtx) -> Result<Process, String>,
) -> Result<(), String> {
    let backend = crate::connect()?;
    ui_platform::runner::run(Box::new(backend), options, launch)
}
