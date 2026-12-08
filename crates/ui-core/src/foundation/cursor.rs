//! Pointer shapes, named after the CSS keywords `wp_cursor_shape_v1` itself derives from.

use std::sync::Arc;

/// A named pointer shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorShape {
    /// The ordinary pointer.
    #[default]
    Arrow,
    /// Text may be selected or entered.
    Text,
    /// Precision work.
    Crosshair,
    /// An interactive element, e.g. a link.
    PointingHand,
    /// The hovered thing can be grabbed.
    Grab,
    /// A grab is in progress.
    Grabbing,
    /// Something may be moved.
    Move,
    /// The action will not be carried out.
    NotAllowed,
    /// A drop here copies.
    Copy,
    /// A drop here creates a shortcut.
    Alias,
    /// The dragged item cannot be dropped here.
    NoDrop,
    /// Resize left/right.
    ResizeHorizontal,
    /// Resize up/down.
    ResizeVertical,
    /// Resize along `\`.
    ResizeDiagonalDownRight,
    /// Resize along `/`.
    ResizeDiagonalUpRight,
    /// A column may be resized.
    ResizeColumn,
    /// A row may be resized.
    ResizeRow,
    /// Pan in any direction.
    AllScroll,
    /// Zoom in.
    ZoomIn,
    /// Zoom out.
    ZoomOut,
}

/// One fully resolved pointer request.
///
/// A named shape is the portable fallback. A document may hide the pointer or supply one
/// owned image whose pixels remain valid after the producer's callback returns.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CursorIcon {
    Shape(CursorShape),
    Hidden,
    Custom(CursorImage),
}

impl Default for CursorIcon {
    fn default() -> Self {
        Self::Shape(CursorShape::default())
    }
}

impl CursorIcon {
    /// The named fallback a host without image support can publish.
    pub fn shape_or_default(&self) -> CursorShape {
        match self {
            Self::Shape(shape) => *shape,
            Self::Hidden | Self::Custom(_) => CursorShape::Arrow,
        }
    }
}

impl From<CursorShape> for CursorIcon {
    fn from(shape: CursorShape) -> Self {
        Self::Shape(shape)
    }
}

/// An owned, tightly packed, top-down, straight-alpha RGBA8 cursor image.
///
/// Dimensions and hotspot are in captured physical pixels. A presentation backend maps them
/// to its seat protocol and either preserves or declines the image's `scale`.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorImage {
    pub width: u32,
    pub height: u32,
    pub hotspot_x: u32,
    pub hotspot_y: u32,
    pub scale: f32,
    pub rgba: Arc<Vec<u8>>,
}
