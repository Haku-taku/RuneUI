//! One window and one loop, whichever platform provides them.
//!
//! A backend's `Session` owns the window, the presenter and the driver; this is the part an
//! app sees, so app code is written once and runs on either host. What one host cannot
//! answer is an `Option`, never a missing method: a Win32 window has no dma-buf, and says so
//! rather than failing to compile.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ui_core::Event;
use ui_core::foundation::geom::Point;
use ui_core::input::clipboard::ClipboardContent;

use crate::present::PresentStats;
use crate::shell_menu::ShellMenuHost;
use crate::view::{App, AppLoop, FrameOutcome};
use crate::window::SurfaceSpec;

/// A drag this app owns, ready for the host to run as an operating-system drag.
#[derive(Clone, Debug)]
pub struct NativeDrag {
    /// What the drop carries.
    pub data: ui_core::DragData,
    /// The dragged node's box when the gesture started, in surface units.
    pub bounds: Option<ui_core::foundation::geom::Rect>,
    /// The press point, in surface units: the image hangs from here under the pointer.
    pub origin: ui_core::foundation::geom::Point,
    /// The element's own pixels, rendered from its subtree alone.
    ///
    /// A host paints this under the pointer instead of photographing the surface, so the
    /// image holds the dragged element and nothing that happened to be around it.
    pub image: Option<DragImage>,
}

/// One element's painting, ready to be shown under the pointer.
#[derive(Clone)]
pub struct DragImage {
    /// Image size in physical pixels.
    pub size: (u32, u32),
    /// Display size in logical surface units, independent of the source buffer density.
    pub logical_size: (u32, u32),
    /// Grab point in logical surface units, used for native surface placement.
    pub logical_hotspot: (i32, i32),
    /// Straight (non-premultiplied) sRGB in BGRA byte order, top-down.
    pub bgra: Vec<u8>,
    /// The grab point inside the image, in image pixels.
    pub hotspot: (i32, i32),
}

impl DragImage {
    pub(crate) fn from_pixels(
        size: (u32, u32),
        bgra: Vec<u8>,
        hotspot: (i32, i32),
        scale: f32,
    ) -> Self {
        let logical_size = (
            (size.0 as f32 / scale).round().max(1.0) as u32,
            (size.1 as f32 / scale).round().max(1.0) as u32,
        );
        let logical_hotspot = (
            (hotspot.0 as f64 * f64::from(logical_size.0) / f64::from(size.0)).round() as i32,
            (hotspot.1 as f64 * f64::from(logical_size.1) / f64::from(size.1)).round() as i32,
        );
        Self {
            size,
            logical_size,
            logical_hotspot,
            bgra,
            hotspot,
        }
    }
}

impl std::fmt::Debug for DragImage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The pixels are megabytes; a report only ever wants the shape.
        formatter
            .debug_struct("DragImage")
            .field("size", &self.size)
            .field("logical_size", &self.logical_size)
            .field("logical_hotspot", &self.logical_hotspot)
            .field("hotspot", &self.hotspot)
            .field("bytes", &self.bgra.len())
            .finish()
    }
}

/// What a host asks for when it hands the engine a loop.
pub struct SessionOptions {
    /// The window to open.
    pub surface: SurfaceSpec,
    /// Draw on every turn instead of one frame per composition callback (a stress knob).
    pub uncapped: bool,
    /// Present through the CPU rasterizer even when a GPU is available.
    pub cpu_presenter: bool,
}

/// One turn's result: whether it drew, and what the target did.
#[derive(Default)]
pub struct Tick {
    pub drew: bool,
    pub outcome: Option<FrameOutcome>,
    pub presented: Option<PresentStats>,
    /// The pointer the frame was built with, for the host's own diagnostics.
    pub pointer: Option<Point>,
}

/// The session an app is given, whichever backend runs it.
pub trait HostSession<A: App>: Sized {
    /// Open the window and its presenter; a refusal is a message the app can print.
    fn open(lp: AppLoop<A>, options: SessionOptions) -> Result<Self, String>;

    /// Intake, decide, draw and pace — everything a frame needs, waiting included.
    fn tick(&mut self) -> Result<Tick, String>;

    /// Whether the window asked to close; the loop is what ends.
    fn finished(&self) -> bool;

    fn lp(&self) -> &AppLoop<A>;

    fn lp_mut(&mut self) -> &mut AppLoop<A>;

    /// The pointer to build the next frame with, overriding the window's own.
    ///
    /// Scripted input needs it, or the frame snaps back to wherever the cursor is.
    fn set_pointer(&mut self, pointer: Option<Point>);

    /// Events the last turn took from the window and dispatched to the app.
    fn events(&self) -> &[Event];

    /// The presenter in use, for the app's own report.
    fn presenter_name(&self) -> Option<String>;

    /// How long the last turn waited for the compositor.
    fn last_wait(&self) -> Duration;

    /// Frame waits so far and their total, for the exit line.
    fn wait_stats(&self) -> (Duration, u32);

    /// CPU time this process has used over its life, where the host reports a process clock.
    fn cpu_seconds(&self) -> Option<f64>;

    /// The client area in logical units, which is what layout and input use.
    fn logical_size(&self) -> (u32, u32);

    /// Physical pixels per logical unit.
    fn scale(&self) -> f32;

    /// Whether the system asks for less motion, where the host can answer.
    ///
    /// Wayland has no protocol for it; the host says `None` rather than guessing.
    fn reduced_motion(&self) -> Option<bool> {
        None
    }

    fn request_close(&mut self);

    /// The platform's classic file context menu, when it has one. A desktop with no such
    /// menu answers `None`, as Wayland's lack of a context-menu protocol does.
    fn shell_menu(&self) -> Option<Arc<dyn ShellMenuHost>> {
        None
    }

    /// Put text on the clipboard; false when the host cannot carry this content.
    fn write_clipboard(&mut self, content: ClipboardContent) -> bool;

    /// Start an operating-system drag carrying `drag`, so another window can take it.
    ///
    /// The engine has already told the source its drag began. The host reports the outcome
    /// as [`Event::Dnd(DndEvent::Finished)`](ui_core::DndEvent::Finished); false means the
    /// host could not start one, and the engine cancels the gesture. `drag.bounds` and
    /// `drag.origin` are where the pointer left this surface, so a host that draws a drag
    /// image takes it from there rather than approximating it.
    fn begin_drag(&mut self, drag: NativeDrag) -> bool;

    /// Read the clipboard as a paste event; false when it holds no text.
    fn request_paste(&mut self) -> bool;

    /// Whether frames reach the screen through the GPU, rather than a CPU presenter.
    fn gpu_present(&self) -> bool;

    /// Render at `factor` device pixels per logical pixel, where a GPU presenter exists.
    fn set_supersample(&mut self, factor: u32);

    /// Frames the compositor took since the last call.
    fn frame_callbacks(&mut self) -> u32;

    /// The output's refresh rate, where the host can report one.
    fn refresh_hz(&self) -> Option<f32>;

    /// dma-bufs in flight and released: a Wayland answer, and `None` where there are none.
    fn dmabuf_stats(&self) -> Option<(usize, u32)>;

    /// Write the last presented frame as a PPM.
    fn dump_frame(&mut self, path: &Path) -> Result<(), String>;

    /// Drain the GPU; how long this takes is the backlog teardown would otherwise inherit.
    fn finish(&mut self);
}
