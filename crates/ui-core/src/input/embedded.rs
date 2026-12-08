//! Input and committed geometry for an embedded producer, independent of its renderer.

use crate::{
    CursorIcon, CursorShape, DragData, Event, Modifiers, Point, Rect, input::dnd::DropEffect,
};
use std::rc::Rc;

/// Routed input uses the same inverse transform and clip as ordinary controls.
pub struct EmbeddedEvent<'a> {
    pub event: &'a Event,
    pub local: Option<Point>,
    pub modifiers: Modifiers,
    pub clicks: u32,
}

/// An operating-system drag an embedded producer started from its own content.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedDrag {
    pub request: u64,
    pub data: DragData,
    /// The press point in the embedded control's border-local coordinates.
    pub origin: Point,
    pub image: Option<crate::CursorImage>,
}

/// One phase of an operating-system drag delivered to an embedded producer.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedDragEvent<'a> {
    pub phase: EmbeddedDragPhase,
    /// The point in the embedded control's border-local coordinates.
    pub local: Point,
    pub types: &'a [String],
    pub data: Option<&'a DragData>,
    pub effect: DropEffect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddedDragPhase {
    Entered,
    Updated,
    Left,
    Dropped,
}

/// A foreign control reached its keyboard focus boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddedFocusRequest {
    Next,
    Previous,
}

/// What a focused foreign control needs from the platform input method.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedIme {
    /// Caret neighbourhood in the embedded control's border-local coordinates.
    pub cursor: Rect,
    pub purpose: crate::input::ime::ContentPurpose,
    /// Text around the caret with byte offsets into it, when the producer supplies it.
    pub surrounding: Option<(String, usize, usize)>,
}

/// A mounted foreign input consumer. Pixel ownership remains outside the engine.
pub trait EmbeddedInput: 'static {
    fn input(&self, event: EmbeddedEvent<'_>) -> bool;
    fn focus(&self, focused: bool);
    fn viewport(&self, rect: Rect, scale: f32, visible: bool);
    /// Replace the host shortcuts that outrank a native-focus page.
    ///
    /// Forwarded-key producers consume the routed event directly and ignore this list.
    fn set_accelerator_chords(&self, _chords: &[crate::input::shortcut::KeyChord]) {}
    fn take_focus_request(&self) -> Option<EmbeddedFocusRequest> {
        None
    }
    fn ime(&self) -> Option<EmbeddedIme> {
        None
    }
    /// The cursor currently requested by the embedded document, if it has one.
    fn cursor(&self) -> Option<CursorShape> {
        None
    }
    /// The full cursor request, including hidden and image cursors.
    fn cursor_icon(&self) -> Option<CursorIcon> {
        self.cursor().map(CursorIcon::from)
    }
    /// Take a host-clipboard paste request made while routing input.
    fn take_paste_request(&self) -> bool {
        false
    }
    /// Deliver text read by the host in response to [`Self::take_paste_request`].
    fn paste(&self, _text: String) -> bool {
        false
    }
    /// Take text an embedded document copied or cut into the host clipboard.
    fn take_clipboard_write(&self) -> Option<crate::input::clipboard::ClipboardContent> {
        None
    }
    /// Take a page-originated drag the host must run as an operating-system drag.
    fn take_drag_request(&self) -> Option<EmbeddedDrag> {
        None
    }
    /// Deliver the final effect of a drag the host ran for this target.
    fn drag_finished(&self, _request: u64, _effect: Option<DropEffect>) {}
    /// Deliver an operating-system drag that crossed this producer.
    fn drag(&self, _event: EmbeddedDragEvent<'_>) -> bool {
        false
    }
}

/// Shared identity compares by pointer, so replacing the consumer invalidates routing.
#[derive(Clone)]
pub struct EmbeddedTarget(pub Rc<dyn EmbeddedInput>);

impl PartialEq for EmbeddedTarget {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for EmbeddedTarget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("EmbeddedTarget")
    }
}
