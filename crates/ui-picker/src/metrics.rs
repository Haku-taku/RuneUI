//! Geometry the model and the view both measure against.

/// One list row's height, which the row window steps by.
pub(crate) const ROW_HEIGHT: f32 = 32.0;

/// The grid's cell height and the gap under it.
pub(crate) const GRID_CELL_HEIGHT: f32 = 136.0;
pub(crate) const GRID_GAP: f32 = 8.0;

/// One grid row's height, including the gap under it: what a vertical arrow steps by.
pub(crate) const GRID_ROW_PITCH: f32 = GRID_CELL_HEIGHT + GRID_GAP;
