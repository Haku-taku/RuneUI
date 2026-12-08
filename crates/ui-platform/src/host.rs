//! The process loop: one wait, every surface, every platform service.
//!
//! A `Host` owns the loop and the surfaces; the platform `Backend` owns the connection and the
//! native objects behind it. Nothing here names a protocol, a file descriptor or a platform.

use std::any::{Any, TypeId};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use std::time::{Duration, Instant};
use ui_core::foundation::collections::{FastMap, FastSet};

use ui_core::input::shortcut::{KeyChord, ShortcutId};
use ui_core::render::draw::ImageEntry;

use crate::app::Capabilities;
use crate::chooser::{ChooserAnswer, ChooserCapabilities, ChooserError, ChooserId, ChooserRequest};
use crate::clipboard::ClipboardContent;
use crate::clipboard::{ClipboardCopy, ClipboardKind};
use crate::file_icons::{FileIconProvider, FileIcons};
use crate::file_operation::{FileOperations, FileOperator};
use crate::hotkeys::{GlobalHotkeyError, GlobalHotkeys};
use crate::ipc::{Channel, Reply};
use crate::jobs::{Jobs, Waker};
use crate::listing::{DirectoryLister, Listings};
use crate::output::OutputInfo;
use crate::places::{Device, Place};
use crate::search::{DirectorySearcher, Searches};
use crate::shell_menu::ShellMenuHost;
use crate::thumbnails::{Thumbnailer, Thumbnails};
use crate::transfer::{Selection, SelectionReader};
use crate::tray::{Icon, Tray, TrayEvent, TrayHandle, TrayId};
use crate::view::App;
use crate::volumes::Volumes;
use crate::watch::{DirectoryWatcher, Watches};
use crate::window::{PopupSpec, SurfaceSpec};
use ui_core::layout::PlatformPanel;

mod engine;
#[cfg(test)]
mod tasks;
pub use engine::Engine;
pub(crate) use engine::WindowContent;

/// How often the loop turns to poll the desktop's colour scheme. The portal's own thread
/// samples at this cadence, and a registry read is cheaper still, so this is the floor.
const THEME_POLL: Duration = Duration::from_secs(1);

/// What a backend needs to open a presentation.
///
/// The app-side half of `OpenOptions` — textures, fonts, shortcuts — belongs to the engine
/// and is applied before the surface exists.
#[derive(Clone, Copy, Debug, Default)]
pub struct PresentationOptions {
    pub uncapped: bool,
    /// Present through the CPU rasterizer even where a GPU is available.
    pub cpu_presenter: bool,
}

/// What a run did, for the application's own diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunStats {
    /// Turns the loop took.
    pub turns: u64,
    /// Frames the surfaces presented.
    pub frames: u64,
}

/// What one non-blocking surface turn did.
#[derive(Clone, Copy, Debug, Default)]
pub struct SurfaceStep {
    /// The surface built and committed a frame.
    pub drew: bool,
}

/// One presentation as the loop sees it: a step that never waits, and when it must be woken.
///
/// The platform implements this for its surface type. `step` drains what has already
/// arrived from the engine it is given, decides, and draws only if a frame is due and the
/// surface can take one. The engine lives outside: the same tree may present through several
/// surfaces, and a presenter only knows the one it owns.
pub trait SurfaceHandle {
    /// Take what arrived and draw a frame for `engine` if one is due.
    fn step(&mut self, engine: &mut Engine) -> Result<SurfaceStep, String>;

    /// Read what the platform delivered for this surface and hand it to `engine`, without
    /// drawing.
    ///
    /// This is the pass a group makes over its panels before it builds a frame: the
    /// pointer crossing from a window onto a panel leaves one surface and enters another
    /// in the same batch, and only the panel's queue holds the half that says where it
    /// went. `step` calls it too, so a surface that has already taken its input this turn
    /// finds nothing left.
    fn intake(&mut self, engine: &mut Engine) -> Result<(), String> {
        let _ = engine;
        Ok(())
    }

    /// Where the pointer stands on this surface, in the tree's coordinates, when it is on it.
    ///
    /// A surface has a pointer only while the pointer is over it; the host asks every
    /// surface of a group so the frame they share is built with the one pointer they share.
    fn pointer(&self) -> Option<ui_core::foundation::geom::Point> {
        None
    }

    /// Whether a move or resize loop the platform started owns this surface right now.
    ///
    /// That loop dispatches this thread's messages until the pointer comes up, so a step
    /// would find nothing to do — and must not pump the queue, which the loop is reading.
    fn moving(&self) -> bool {
        false
    }

    /// Build a frame for a surface a move loop is moving; true when one was handed over.
    ///
    /// The loop dispatches only input and the timer it armed, so this tick is the surface's
    /// only chance to draw while it follows the pointer.
    fn pump_moved(&mut self, engine: &mut Engine) -> bool {
        let _ = engine;
        false
    }

    /// A texture was added to this surface's engine.
    ///
    /// Registration is the engine's, so the default is to do nothing; a presenter that
    /// caches textures may use this to know one is coming.
    fn add_image(&mut self, image: &ui_core::render::draw::ImageEntry) -> Result<(), String> {
        let _ = image;
        Ok(())
    }

    /// The next turn needed after stepping, including engine timers and presentation pacing.
    /// `None` leaves engine demand to the host; input can always wake the wait earlier.
    fn next_deadline(&self, engine: &Engine) -> Option<Instant>;

    /// The host asked the engine for a frame; a presenter that paces its own chain may act.
    fn frame_requested(&mut self) {}

    fn is_closed(&self) -> bool;

    /// Copies the last frame asked for, each with the serial it must be served under.
    ///
    /// The host owns the clipboard, so a surface hands over the request instead of serving
    /// it; paste requests are the surface's own business and never reach here.
    fn take_copies(&mut self, engine: &mut Engine) -> Vec<ClipboardCopy>;

    /// Open a surface of this one's own for the panel `node`, hung off it per `spec`.
    ///
    /// The panel's subtree is painted by the engine, and `node` is what the new surface
    /// hands back to [`Engine::present_panel`] each frame. The default is a presentation
    /// with no popups, and the host then paints the panel in this surface: a panel must
    /// never disappear because a surface could not be opened.
    fn open_popup(
        &mut self,
        node: ui_core::NodeId,
        spec: PopupSpec,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        let _ = (node, spec);
        Err("this presentation has no popup surfaces".into())
    }

    /// Open a window of this one's own for the panel `node`, modal when asked.
    ///
    /// Unlike a popup it carries the platform's frame and takes the keyboard like any
    /// window, and it stays until the app stops declaring the panel. `title` is the app's
    /// localized name for it. A surface whose platform has no windows returns the refusal,
    /// and the host falls back to a popup and then to painting the panel in this surface.
    fn open_panel_window(
        &mut self,
        node: ui_core::NodeId,
        spec: PopupSpec,
        title: &str,
        modal: bool,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        let _ = (node, spec, title, modal);
        Err("this presentation has no window surfaces".into())
    }

    /// Move or resize a popup this surface opened, per `spec`.
    ///
    /// The default keeps the surface where it is: a platform that cannot reposition a popup
    /// closes and reopens it instead.
    fn reconfigure(&mut self, spec: PopupSpec) -> Result<(), String> {
        let _ = spec;
        Ok(())
    }

    /// Open a dialog window belonging to this surface, per `spec`.
    ///
    /// The dialog is a surface of its own with an engine of its own; the platform stacks it
    /// above this one, and closes it when this one goes. The platform owns modality,
    /// activation and stacking policy. The host consumes any parent input the platform
    /// still delivers while that modal dialog is open.
    ///
    /// The default is a presentation with no dialog windows. The host then reports the
    /// refusal to the caller, which can present the same content in its own window.
    fn open_dialog(
        &mut self,
        spec: SurfaceSpec,
        options: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        let _ = (spec, options);
        Err("this presentation has no dialog surfaces".into())
    }

    /// What this surface's platform offers as a native file chooser, when it offers one.
    ///
    /// `None` means the platform has no chooser for this surface — the drawn picker is the
    /// only implementation there. The capabilities are read before every request, so a
    /// backend that loses its portal service simply stops answering here.
    fn chooser_capabilities(&self) -> Option<ChooserCapabilities> {
        None
    }

    /// Start a native file chooser parented to this surface.
    ///
    /// A backend that can answer at once may return the answer through
    /// [`chooser_events`](Self::chooser_events) in the same call; one that cannot (a
    /// portable portal dialog, a Windows dialog that runs its own message loop) queues it
    /// and returns. `Ok` means the chooser is running, and the host now expects exactly
    /// one event carrying `id`. An `Err` means nothing started and no event will come.
    fn choose(&mut self, id: ChooserId, request: ChooserRequest) -> Result<(), ChooserError> {
        let _ = (id, request);
        Err(ChooserError::Unavailable(
            "this presentation has no native file chooser".into(),
        ))
    }

    /// Answers that finished since the last turn, each exactly once.
    fn chooser_events(&mut self) -> Vec<(ChooserId, ChooserAnswer)> {
        Vec::new()
    }

    /// Ask the platform to close this surface, as the user's own close button would.
    fn request_close(&mut self) {}

    /// The close request the platform or a programmatic request queued, once.
    ///
    /// The host negotiates it with the retained author before the surface goes away. A
    /// backend that has no separate request state leaves this empty and reports closure
    /// through [`is_closed`](Self::is_closed).
    fn take_close_request(&mut self) -> Option<crate::app::CloseReason> {
        None
    }

    /// Set the smallest client area the user may size this window to.
    fn set_min_size(&mut self, _size: Option<(u32, u32)>) {}

    fn set_title(&mut self, _title: &str) {}

    /// Build the next frame with `pointer` instead of where the platform says it is.
    /// Scripted input uses it; a platform with no pointer override ignores it.
    fn set_pointer_override(&mut self, _pointer: Option<ui_core::foundation::geom::Point>) {}

    /// Render at `factor` device pixels per logical pixel, where a GPU presenter exists.
    fn set_supersample(&mut self, _factor: u32) {}

    /// Write the last presented frame as a PPM, where the platform keeps one.
    fn dump_frame(&mut self, _path: &std::path::Path) -> Result<(), String> {
        Err("this presentation keeps no frame to dump".into())
    }
}

/// One font the surface draws with: bytes under the family name that resolves to them.
///
/// The engine ships no font, and an icon face a control names by family is usually not
/// installed on the machine either, so whoever distributes the app supplies the bytes.
#[derive(Clone)]
pub struct FontFace {
    pub name: String,
    pub data: Arc<[u8]>,
}

/// What to bring up with a surface.
pub struct OpenOptions {
    /// Draw on every turn instead of one frame per compositor callback.
    pub uncapped: bool,
    /// Present through the CPU rasterizer even where a GPU is available.
    pub cpu_presenter: bool,
    /// Device pixels per logical pixel the renderer draws at, where a GPU presenter exists.
    pub supersample: u32,
    /// Textures the surface draws before its first frame.
    pub images: Vec<ImageEntry>,
    /// Chords this surface's app answers through `App::shortcut`, bound before its first
    /// frame: a key the surface exists for (an overlay's Escape) is not known to the app's
    /// build, which has no way to register one.
    pub shortcuts: Vec<(KeyChord, ShortcutId)>,
    /// Families registered before the first frame, so a build that draws an icon by name
    /// finds its glyph.
    pub fonts: Vec<FontFace>,
    /// The fallback families text resolves through, in order: the same stack an `AppLoop`
    /// takes at construction. A surface opened through the host lays its text out with these,
    /// so a build that needs a CJK face does not silently fall to the host's default.
    pub stack: Vec<String>,
    /// The look of the engine's own menu, when the process resolved one.
    pub menu_style: Option<crate::menu::MenuStyle>,
    /// The words of the engine's built-in text rows, when the process has them.
    pub text_menu_labels: Option<crate::menu::TextMenuLabels>,
    /// Draw this window on the template lane instead of the element tree.
    pub template: bool,
    /// The process's signal store; a template window builds its components against it.
    pub signals: Option<ui_core::SharedSignals>,
    #[doc(hidden)]
    pub tasks: ui_core::TaskScope,
    /// The application API's style pass, installed on a template lane.
    pub style_resolver: Option<Rc<crate::style_pass::CssStyleResolver>>,
    /// The application API's root style environment, for the frame and style pass.
    pub style_env: Option<Arc<ui_core::Env>>,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            uncapped: false,
            cpu_presenter: false,
            supersample: 1,
            images: Vec::new(),
            shortcuts: Vec::new(),
            fonts: Vec::new(),
            stack: Vec::new(),
            menu_style: None,
            text_menu_labels: None,
            template: false,
            signals: None,
            tasks: ui_core::TaskScope::default(),
            style_resolver: None,
            style_env: None,
        }
    }
}

/// What an application message may ask of the loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Quit,
}

/// The context a turn callback gets: ask for what the loop itself must do.
pub struct LoopCtx<'a> {
    quit: &'a mut bool,
    deadline: &'a mut Option<Instant>,
    outputs: &'a [OutputInfo],
}

impl LoopCtx<'_> {
    /// Stop the loop after this turn.
    pub fn quit(&mut self) {
        *self.quit = true;
    }

    /// Wake the loop at `at` with nothing arriving; `None` drops the deadline.
    pub fn set_deadline(&mut self, at: Option<Instant>) {
        *self.deadline = at;
    }

    /// The outputs as of this turn.
    pub fn outputs(&self) -> &[OutputInfo] {
        self.outputs
    }
}

/// A surface this process opened, by the loop's own bookkeeping.
///
/// Stable for the surface's whole life: closing another surface must not make a held id
/// name a different one, which an index into the live list would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceId(u64);

impl SurfaceId {
    /// The stable numeric identity used when a surface crosses an extension boundary.
    pub const fn value(self) -> u64 {
        self.0
    }

    /// The host identity behind a window handle.
    pub const fn from_window(id: crate::app::WindowId) -> Self {
        Self(id.value())
    }
}

impl From<SurfaceId> for crate::app::WindowId {
    fn from(id: SurfaceId) -> Self {
        crate::app::WindowId::from_surface(id)
    }
}

/// The surface a dialog belongs to, and whether it holds that surface's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DialogLink {
    parent: SurfaceId,
    modal: bool,
}

/// A native chooser that is running, and the one callback its answer may reach.
struct PendingChooser {
    id: ChooserId,
    /// The surface whose input the chooser holds, and whose life the chooser shares.
    parent: SurfaceId,
    done: Option<ChooserCallback>,
}

/// What a message handler may ask of the loop: the outputs it can see, and a surface.
///
/// A command that arrives over the channel has no surface of its own — a daemon holds none
/// until a pin asks for one — so answering it needs the loop's own door, not just the reply.
pub struct MessageCtx<'a> {
    outputs: &'a [OutputInfo],
    backend: &'a mut dyn Backend,
    surfaces: &'a mut Vec<LiveSurface>,
    next_surface: &'a Cell<u64>,
    /// Native choosers this process is waiting for; the answer is delivered by the host.
    choosers: &'a mut ChooserQueue,
    /// A surface appeared or took a texture while the loop was turning. It has drawn
    /// nothing yet, so the loop must turn again before it blocks.
    pending_draw: &'a mut bool,
}

/// The callback a chooser's answer reaches, on the loop's own thread.
///
/// It gets no context on purpose: a drawn picker answers from its own `App`, where no
/// message door exists, and the two implementations must be indistinguishable to a caller.
/// Work that needs the loop — opening the next dialog — belongs to the app's next turn,
/// which sees the answer in its own state.
pub type ChooserCallback = Box<dyn FnOnce(ChooserAnswer)>;

/// Native choosers waiting for an answer, and the ids they were given.
///
/// The queue lives in the host, not in a surface: a platform may run the dialog on a thread
/// of its own, and the answer must come back through the surface that owns it, never
/// through whichever surface happened to be stepped first.
#[derive(Default)]
struct ChooserQueue {
    next: u64,
    pending: Vec<PendingChooser>,
}

impl ChooserQueue {
    fn next_id(&mut self) -> ChooserId {
        let id = ChooserId::from_u64(self.next);
        self.next += 1;
        id
    }

    fn take(&mut self, id: ChooserId) -> Option<PendingChooser> {
        let index = self.pending.iter().position(|pending| pending.id == id)?;
        Some(self.pending.remove(index))
    }
}

/// A surface, its id, and the engine it presents, with the panels it put on surfaces of
/// their own.
struct LiveSurface {
    id: SurfaceId,
    root: Box<dyn SurfaceHandle>,
    /// The surface this one is a dialog of, when it is one.
    dialog: Option<DialogLink>,
    /// A modal child is open: this surface paints, but takes no delivered input.
    blocked: bool,
    /// A native chooser owned by this surface is running. It is not a dialog surface the
    /// host steps, so its input hold is remembered here and folded into `blocked` each turn.
    native_blocked: bool,
    panels: Vec<PanelBinding>,
    /// Panels whose surface the platform took back — a click outside, Escape. The panel
    /// still being declared does not reopen it: the app is about to undeclare it.
    dismissed: FastSet<ui_core::NodeId>,
    /// Panels the platform refused a surface for. They are painted by their parent, and
    /// asking again every frame would only fail every frame.
    refused: FastSet<ui_core::NodeId>,
    /// A normal close request the author accepted; the surface leaves this turn.
    accepted_close: Option<crate::app::CloseReason>,
    engine: Engine,
}

/// One panel of a group that the platform shows in a surface of its own.
struct PanelBinding {
    node: ui_core::NodeId,
    parent: Option<ui_core::NodeId>,
    window: bool,
    /// What the platform was last told: a different request means the panel moved or
    /// resized, and the surface must follow.
    spec: PopupSpec,
    handle: Box<dyn SurfaceHandle>,
}

fn retain_panels(panels: &mut Vec<PanelBinding>, mut keep: impl FnMut(&PanelBinding) -> bool) {
    let previous = std::mem::take(panels);
    let mut removed = FastSet::default();
    for binding in &previous {
        if binding
            .parent
            .is_some_and(|parent| removed.contains(&parent))
            || !keep(binding)
        {
            removed.insert(binding.node);
        }
    }
    // Wayland requires child popups to be destroyed before the parent they attach to.
    for binding in previous.into_iter().rev() {
        if !removed.contains(&binding.node) {
            panels.push(binding);
        }
    }
    panels.reverse();
}

/// What the platform is asked to show for a laid-out panel.
fn popup_spec(panel: &PlatformPanel, grid: f32) -> PopupSpec {
    PopupSpec {
        rect: crate::window::snap_surface_rect(panel.rect, grid),
        anchor: snap_panel(panel.anchor, grid),
        side: panel.side,
        align: panel.align,
        offset: panel.offset,
        constraint: if panel.constrain_to_bounds {
            let vertical = matches!(
                panel.side,
                ui_core::layout::Side::Below | ui_core::layout::Side::Above
            );
            crate::window::Constraint {
                slide_x: vertical,
                slide_y: !vertical,
                ..crate::window::Constraint::default()
            }
        } else {
            crate::window::Constraint::default()
        },
        resize: panel.constrain_to_bounds,
        interactive: panel.interactive,
    }
}

/// The anchor moved onto the whole pixels its surface is rasterized on, keeping its extent.
fn snap_panel(rect: ui_core::foundation::geom::Rect, grid: f32) -> ui_core::foundation::geom::Rect {
    let origin = crate::window::snap_surface_origin(rect.origin, grid);
    ui_core::foundation::geom::Rect::new(origin.x, origin.y, rect.size.w, rect.size.h)
}

/// The nearest panel an inner one hangs off, so a nested panel parents the outer one.
///
/// A framed panel is also a presentation parent for its nested popups.
fn panel_parent(tree: &ui_core::tree::Tree, node: ui_core::NodeId) -> Option<ui_core::NodeId> {
    let mut cursor = tree.get(node)?.parent;
    while let Some(nid) = cursor {
        if tree.platform_panels().iter().any(|panel| panel.node == nid) {
            return Some(nid);
        }
        cursor = tree.get(nid)?.parent;
    }
    None
}

fn window_content(app: Box<dyn App>, retained: bool) -> WindowContent {
    if retained {
        WindowContent::retained_compatibility(app)
    } else {
        WindowContent::Legacy(app)
    }
}

/// Build the engine a surface presents for: the app plus everything the open declared
/// before its first frame.
fn engine_for(
    content: WindowContent,
    options: &mut OpenOptions,
    timing: PointerTiming,
) -> Result<Engine, String> {
    let stack: Vec<&str> = options.stack.iter().map(String::as_str).collect();
    let mut engine = match content {
        WindowContent::Retained(build) => {
            let signals = options
                .signals
                .take()
                .ok_or("a retained window needs the process signal store")?;
            let mut engine = Engine::retained(build, &stack, signals);
            if let Some(frame) = engine.template_mut() {
                frame.set_panel_surfaces(true);
                frame.set_pointer_timing(timing);
                frame.set_style_pass(options.style_resolver.take(), options.style_env.take());
            }
            engine
        }
        WindowContent::Legacy(app) => {
            let mut engine = Engine::legacy(app, &stack);
            if let Some(runtime) = engine.legacy_mut() {
                runtime.set_pointer_timing(timing);
                runtime.set_panel_surfaces(true);
            }
            engine
        }
    };
    engine.attach_tasks(options.tasks.clone());
    for image in options.images.drain(..) {
        engine.register_image(image);
    }
    for face in options.fonts.drain(..) {
        if !engine.register_font(&face.name, face.data) {
            return Err(format!("the font {} could not be registered", face.name));
        }
    }
    for (chord, id) in options.shortcuts.drain(..) {
        if let Some(runtime) = engine.legacy_mut() {
            runtime.bind_shortcut(chord, id);
        }
    }
    if let Some(style) = options.menu_style.take() {
        if let Some(runtime) = engine.legacy_mut() {
            runtime.set_menu_style(style);
        }
    }
    if let Some(labels) = options.text_menu_labels.take() {
        if let Some(runtime) = engine.legacy_mut() {
            runtime.set_text_menu_labels(Some(labels));
        }
    }
    Ok(engine)
}

impl MessageCtx<'_> {
    /// The outputs as of this turn.
    pub fn outputs(&self) -> &[OutputInfo] {
        self.outputs
    }

    /// Open a surface on the host's connection; the loop ticks it from then on.
    pub fn open(
        &mut self,
        spec: SurfaceSpec,
        app: Box<dyn App>,
        mut options: OpenOptions,
    ) -> Result<SurfaceId, String> {
        let presentation = PresentationOptions {
            uncapped: options.uncapped,
            cpu_presenter: options.cpu_presenter,
        };
        let timing = self.backend.pointer_timing();
        let content = window_content(app, options.template);
        let engine = engine_for(content, &mut options, timing)?;
        let id = SurfaceId(self.next_surface.get());
        self.next_surface.set(id.0 + 1);
        let mut handle = self.backend.open_for_surface(id, spec, presentation)?;
        handle.set_supersample(options.supersample);
        // The surface has not been stepped: the turn that opened it is already past the
        // surfaces, so without this the loop would sleep on a surface nobody drew.
        *self.pending_draw = true;
        self.surfaces.push(LiveSurface {
            id,
            root: handle,
            dialog: None,
            blocked: false,
            native_blocked: false,
            panels: Vec::new(),
            dismissed: FastSet::default(),
            refused: FastSet::default(),
            accepted_close: None,
            engine,
        });
        Ok(id)
    }

    /// Open a dialog window belonging to `parent`; the loop ticks it from then on.
    ///
    /// The dialog's engine is its own, like every surface's. The parent stays on screen and
    /// keeps painting. The backend asks the platform for modal treatment; while a modal
    /// dialog is open the host filters parent input that the platform still delivers.
    pub fn open_dialog(
        &mut self,
        parent: SurfaceId,
        spec: SurfaceSpec,
        app: Box<dyn App>,
        mut options: OpenOptions,
    ) -> Result<SurfaceId, String> {
        let modal = spec
            .dialog_modal()
            .ok_or("a dialog surface is opened with SurfaceSpec::dialog")?;
        let index = self
            .surfaces
            .iter()
            .position(|group| group.id == parent)
            .ok_or("no such surface")?;
        let presentation = PresentationOptions {
            uncapped: options.uncapped,
            cpu_presenter: options.cpu_presenter,
        };
        let timing = self.backend.pointer_timing();
        let content = window_content(app, options.template);
        let engine = engine_for(content, &mut options, timing)?;
        let mut handle = self.surfaces[index].root.open_dialog(spec, presentation)?;
        handle.set_supersample(options.supersample);
        let id = SurfaceId(self.next_surface.get());
        self.next_surface.set(id.0 + 1);
        // The dialog has not been stepped either, for the same reason a new surface has not.
        *self.pending_draw = true;
        self.surfaces.push(LiveSurface {
            id,
            root: handle,
            dialog: Some(DialogLink { parent, modal }),
            blocked: false,
            native_blocked: false,
            panels: Vec::new(),
            dismissed: FastSet::default(),
            refused: FastSet::default(),
            accepted_close: None,
            engine,
        });
        Ok(id)
    }

    /// What `parent`'s platform offers as a native chooser, if anything.
    pub fn chooser_capabilities(&self, parent: SurfaceId) -> Option<ChooserCapabilities> {
        self.surfaces
            .iter()
            .find(|group| group.id == parent)
            .and_then(|group| group.root.chooser_capabilities())
    }

    /// Ask the platform to run its own file chooser for `parent`.
    ///
    /// The request is checked against the provider's capabilities first: a feature the
    /// provider cannot honour is [`ChooserError::Unsupported`], so the caller can fall back
    /// to the drawn picker rather than accept a dialog missing what it asked for. On `Ok`
    /// the parent's input is held until the answer arrives, exactly like a modal dialog
    /// surface, and `done` runs once on the loop's thread — even when the parent closes
    /// first, where the answer is [`ChooserError::Cancelled`].
    pub fn choose_native(
        &mut self,
        parent: SurfaceId,
        request: ChooserRequest,
        done: impl FnOnce(ChooserAnswer) + 'static,
    ) -> Result<ChooserId, ChooserError> {
        request.validate().map_err(ChooserError::Failed)?;
        let index = self
            .surfaces
            .iter()
            .position(|group| group.id == parent)
            .ok_or_else(|| ChooserError::Failed("no such surface".to_string()))?;
        if self
            .choosers
            .pending
            .iter()
            .any(|pending| pending.parent == parent)
        {
            // One parent has one input state; a second dialog would make the first's
            // completion unblock a surface the second still holds.
            return Err(ChooserError::Failed(
                "a chooser is already open for this surface".to_string(),
            ));
        }
        let capabilities = self.surfaces[index]
            .root
            .chooser_capabilities()
            .ok_or_else(|| {
                ChooserError::Unavailable(
                    "this presentation has no native file chooser".to_string(),
                )
            })?;
        if let Some(feature) = capabilities.missing(&request) {
            return Err(ChooserError::Unsupported(feature));
        }
        let modal = request.modal;
        let id = self.choosers.next_id();
        self.choosers.pending.push(PendingChooser {
            id,
            parent,
            done: Some(Box::new(done)),
        });
        // The hold is set before the call: a Windows dialog runs its own message loop from
        // inside it, and the parent must already be untouchable if that loop turns.
        self.surfaces[index].native_blocked = modal;
        if let Err(error) = self.surfaces[index].root.choose(id, request) {
            if let Some(pending) = self.choosers.take(id) {
                let _ = pending.done;
            }
            self.surfaces[index].native_blocked = false;
            return Err(error);
        }
        // A backend that answered inside `choose` has no other chance to wake the loop: the
        // answer is queued, but nothing arrived on the platform's wait. One extra turn
        // drains it; an asynchronous provider takes a no-op turn and then waits for its
        // own wake.
        *self.pending_draw = true;
        Ok(id)
    }

    /// Add a texture to a surface this handler opened.
    pub fn add_image(
        &mut self,
        id: SurfaceId,
        image: ui_core::render::draw::ImageEntry,
    ) -> Result<(), String> {
        let group = self
            .surfaces
            .iter_mut()
            .find(|group| group.id == id)
            .ok_or("no such surface")?;
        group.engine.register_image(image.clone());
        group.root.add_image(&image)?;
        // Registering a texture changes what a running surface shows only when it builds
        // again: the app put the node that draws it into its own state, and nothing else
        // will make the surface draw.
        group.engine.invalidate_build();
        group.root.frame_requested();
        *self.pending_draw = true;
        Ok(())
    }

    /// Have `id` build a frame on the next turn.
    ///
    /// A request that changed what a running surface draws reaches the app only through
    /// its next build; without this the old frame stays on screen until input arrives.
    pub fn invalidate_build(&mut self, id: SurfaceId) -> Result<(), String> {
        let group = self
            .surfaces
            .iter_mut()
            .find(|group| group.id == id)
            .ok_or("no such surface")?;
        group.engine.invalidate_build();
        group.root.frame_requested();
        *self.pending_draw = true;
        Ok(())
    }

    /// Schedule a frame without invalidating clean component output.
    pub fn request_frame(&mut self, id: SurfaceId) -> Result<(), String> {
        let group = self
            .surfaces
            .iter_mut()
            .find(|group| group.id == id)
            .ok_or("no such surface")?;
        group.engine.request_frame();
        group.root.frame_requested();
        *self.pending_draw = true;
        Ok(())
    }

    /// Whether `id` still names a surface on screen.
    ///
    /// A pressed hotkey may open a surface only when none is already there; the answer comes
    /// from the loop, which owns the lifecycle, not from a flag the app would have to clear.
    pub fn is_open(&self, id: SurfaceId) -> bool {
        self.surfaces
            .iter()
            .any(|group| group.id == id && !group.root.is_closed())
    }

    /// Put `content` on the clipboard from a handler that owns no surface.
    ///
    /// A command's answer is sometimes a copy, and the command itself exits. The serial is
    /// the loop's own: a platform whose clipboard needs one learns it from surface input, and
    /// one that offers a privileged clipboard channel needs none. False when the platform has
    /// no clipboard at all.
    pub fn copy(&mut self, content: ClipboardContent, kind: ClipboardKind) -> bool {
        self.backend.set_clipboard_copy(ClipboardCopy {
            content,
            kind,
            serial: 0,
        })
    }

    /// The MIME types the process's selection offers, for a command that reads it.
    pub fn selection_offers(&mut self) -> Vec<String> {
        self.backend
            .selection_reader()
            .map(|reader| reader.offers())
            .unwrap_or_default()
    }

    /// Start reading one MIME of the selection; its bytes arrive through
    /// [`take_selection`](Self::take_selection) on a later turn.
    pub fn read_selection(&mut self, mime: &str) -> bool {
        self.backend
            .selection_reader()
            .is_some_and(|reader| reader.read(mime))
    }

    /// A selection read finished since the last call: the payload, once.
    ///
    /// Called from the turn callback, where a command's deferred answer also lives.
    pub fn take_selection(&mut self) -> Option<Selection> {
        self.backend
            .selection_reader()
            .and_then(|reader| reader.poll())
    }

    /// Bind a chord; a press later reaches the handler set with `Host::on_hotkey`.
    pub fn bind_hotkey(
        &mut self,
        chord: KeyChord,
        id: ShortcutId,
    ) -> Result<(), GlobalHotkeyError> {
        register_hotkey(&mut *self.backend, chord, id)
    }

    /// Give the chord back. A platform without hotkeys has nothing to release.
    pub fn unbind_hotkey(&mut self, id: ShortcutId) {
        release_hotkey(&mut *self.backend, id);
    }
}

/// The backend's global registry, which both the message context and the runner reach.
fn register_hotkey(
    backend: &mut dyn Backend,
    chord: KeyChord,
    id: ShortcutId,
) -> Result<(), GlobalHotkeyError> {
    match backend.hotkeys() {
        Some(hotkeys) => hotkeys.register(chord, id),
        None => Err(GlobalHotkeyError::Unsupported),
    }
}

fn release_hotkey(backend: &mut dyn Backend, id: ShortcutId) {
    if let Some(hotkeys) = backend.hotkeys() {
        hotkeys.unregister(id);
    }
}

pub use ui_core::input::PointerTiming;

/// A process-scoped service that participates in the host loop.
///
/// Extensions are created by the platform backend and live beside it. The host pumps
/// them, wakes for their deadlines and closes them before the native connection falls.
pub trait HostExtension: 'static {
    fn pump(&self) {}

    fn next_deadline(&self) -> Option<Instant> {
        None
    }

    fn close_all(&self) {}

    fn is_idle(&self) -> bool {
        true
    }
}

/// One extension plus the typed value applications may discover.
pub struct HostExtensionEntry {
    service: Option<Rc<dyn Any>>,
    lifecycle: Rc<dyn HostExtension>,
}

impl HostExtensionEntry {
    pub fn new(lifecycle: Rc<dyn HostExtension>) -> Self {
        Self {
            service: None,
            lifecycle,
        }
    }

    pub fn with_service<Service: 'static>(
        service: Rc<Service>,
        lifecycle: Rc<dyn HostExtension>,
    ) -> Self {
        Self {
            service: Some(service),
            lifecycle,
        }
    }
}

/// The extension services installed by one backend.
#[derive(Clone, Default)]
pub struct HostExtensions {
    lifecycle: Vec<Rc<dyn HostExtension>>,
    services: FastMap<TypeId, Rc<dyn Any>>,
}

impl HostExtensions {
    /// Build one registry from a backend's entries.
    ///
    /// A backend registers at most one provider per service type; if it repeats a type,
    /// the later registration wins.
    pub fn new(entries: Vec<HostExtensionEntry>) -> Self {
        let mut lifecycle = Vec::with_capacity(entries.len());
        let mut services = FastMap::default();
        for entry in entries {
            if let Some(service) = entry.service {
                services.insert(Any::type_id(service.as_ref()), service);
            }
            lifecycle.push(entry.lifecycle);
        }
        Self {
            lifecycle,
            services,
        }
    }

    pub fn get<Service: 'static>(&self) -> Option<Rc<Service>> {
        self.services
            .get(&TypeId::of::<Service>())?
            .clone()
            .downcast::<Service>()
            .ok()
    }

    pub(crate) fn pump(&self) {
        for extension in &self.lifecycle {
            extension.pump();
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.lifecycle
            .iter()
            .filter_map(|extension| extension.next_deadline())
            .min()
    }

    pub(crate) fn close_all(&self) {
        for extension in &self.lifecycle {
            extension.close_all();
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.lifecycle.iter().all(|extension| extension.is_idle())
    }
}

/// The platform half: open surfaces, hold the connection, wait, serve the clipboard.
///
/// `wait` is the only blocking call in the process's loop. It polls the platform's handles
/// (the compositor connection, the clipboard pipes) and returns; surfaces then dispatch what
/// arrived. A backend may add its own sources to that poll as the loop grows.
pub trait Backend {
    /// Optional framework extensions configured by this backend.
    fn extensions(&mut self) -> Vec<HostExtensionEntry> {
        Vec::new()
    }

    /// Open one presentation with the host-assigned surface id.
    ///
    /// Backends that need the id for a surface-scoped service override this. Existing
    /// implementations keep their simpler [`open`](Self::open) method.
    fn open_for_surface(
        &mut self,
        _surface: SurfaceId,
        spec: SurfaceSpec,
        options: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        self.open(spec, options)
    }

    /// Open one presentation when the backend does not need its host-assigned id.
    ///
    /// A backend overrides this or [`open_for_surface`](Self::open_for_surface), whichever
    /// gives it the identity its surface-scoped services need.
    fn open(
        &mut self,
        _spec: SurfaceSpec,
        _options: PresentationOptions,
    ) -> Result<Box<dyn SurfaceHandle>, String> {
        Err(String::from(
            "the backend did not implement surface presentation",
        ))
    }

    /// What this platform's windows can answer, fixed when the backend was built.
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    /// How this desktop decides that two presses are one multi-click.
    ///
    /// The default is the desktop convention; a platform with a system setting overrides it
    /// so a picker follows what the user tuned in the control panel.
    fn pointer_timing(&self) -> PointerTiming {
        PointerTiming::default()
    }

    /// Publish a copy the loop drained from a surface. False when no clipboard exists.
    fn set_clipboard_copy(&mut self, copy: ClipboardCopy) -> bool;

    /// Answer selection requests that arrived since the last call.
    fn serve_clipboard(&mut self) -> Result<(), String>;

    /// The process's selection reader, when this platform can read one.
    fn selection_reader(&mut self) -> Option<&mut (dyn SelectionReader + 'static)> {
        None
    }

    /// When this backend must be woken with nothing arriving (a clipboard read that is
    /// about to time out). `None` means it only moves when something happens.
    fn next_deadline(&self) -> Option<Instant> {
        None
    }

    /// Block until an event, a source, or `timeout`; `None` waits for an event.
    fn wait(&mut self, timeout: Option<Duration>) -> Result<(), String>;

    /// Send whatever the turn queued.
    fn flush(&mut self);

    /// The host or the backend asked to end the loop.
    fn should_quit(&self) -> bool {
        false
    }

    /// Open the process's local channel. The backend keeps the socket in its wait set; the
    /// returned handle is what the loop polls for messages.
    fn listen(&mut self, name: &str) -> Result<Box<dyn Channel>, String> {
        let _ = name;
        Err("this platform has no local channel".into())
    }

    /// The outputs as they are now; empty when the platform reports none.
    fn outputs(&mut self) -> Vec<OutputInfo> {
        Vec::new()
    }

    /// The user's preferred UI languages, most preferred first, as BCP-47 tags.
    ///
    /// The default is the POSIX environment's answer, which is what a Linux session
    /// states; a platform whose system API reports it another way overrides this.
    fn system_languages(&self) -> Vec<String> {
        crate::locale::posix_system_languages()
    }

    /// The system's colour-scheme preference, when the platform reports one.
    ///
    /// The host owns the watcher so a change can force a frame: no event arrives to say
    /// the desktop turned dark, and a window that is idle would never see it.
    fn theme_watcher(&mut self) -> Option<Box<dyn crate::theme::ThemeWatcher>> {
        None
    }

    /// Whether the system asks for less motion, where the platform reports it.
    fn reduced_motion(&self) -> Option<bool> {
        None
    }

    /// Persistent wake notification: a wake before wait must also end that wait.
    /// Without it Jobs run on the next turn; local tasks are unavailable.
    fn waker(&mut self) -> Option<Arc<dyn Waker>> {
        None
    }

    /// The system-wide hotkeys this backend can provide, opened on the first request.
    ///
    /// The platform is fixed when the backend is built; a platform with several transports
    /// picks one here, at runtime, because only the running desktop knows what it has.
    fn hotkeys(&mut self) -> Option<&mut (dyn GlobalHotkeys + 'static)> {
        None
    }

    /// Put `icon` in the system tray, reporting what the user does through
    /// [`Self::tray_events`].
    ///
    /// `id` is what every later report for this icon carries. The default is a platform with
    /// no notification area, which is what the error says.
    fn create_tray(&mut self, id: TrayId, icon: Icon) -> Result<Box<dyn TrayHandle>, String> {
        let _ = (id, icon);
        Err("this platform has no system tray".into())
    }

    /// What the user did to a tray icon since the last call, in order.
    fn tray_events(&mut self) -> Vec<(TrayId, TrayEvent)> {
        Vec::new()
    }

    /// The platform's thumbnail source, or `None` where the platform has no thumbnail
    /// system. Called once, when the host is built; the provider runs on its own worker.
    fn thumbnails(&mut self) -> Option<Box<dyn Thumbnailer>> {
        None
    }

    /// The platform's file-type icons, or `None` where it has none. Called once, when the
    /// host is built; the provider runs on its own worker.
    fn file_icons(&mut self) -> Option<Box<dyn FileIconProvider>> {
        None
    }

    /// The platform's directory lister, or `None` where it cannot list directories. Called
    /// once, when the host is built; the provider runs on its own worker.
    fn file_listing(&mut self) -> Option<Box<dyn DirectoryLister>> {
        None
    }

    /// The platform's file operations, or `None` where it cannot copy, trash or link files.
    /// Called once, when the host is built; the service runs on its own worker.
    fn file_operator(&mut self) -> Option<Box<dyn FileOperator>> {
        None
    }

    /// The platform's classic file context menu, or `None` where its desktop has none. The
    /// answer is stateless: every call builds the menu for the selection it is given.
    fn shell_menu(&mut self) -> Option<Arc<dyn ShellMenuHost>> {
        None
    }

    /// The platform's recursive search, or `None` where it cannot walk directories. Called
    /// once, when the host is built; the walk runs on its own worker.
    fn file_search(&mut self) -> Option<Box<dyn DirectorySearcher>> {
        None
    }

    /// The platform's directory watcher, or `None` where it cannot watch one. Called once,
    /// when the host is built; a watch runs on a thread of its own.
    fn file_watch(&mut self) -> Option<Box<dyn DirectoryWatcher>> {
        None
    }

    /// The platform's mounting of volumes that are not mounted, or `None` where it has no
    /// removable media to mount. Called once, when the host is built; enumeration and
    /// mounting run on the service's own worker.
    fn volume_mounter(&mut self) -> Option<Box<dyn crate::volumes::VolumeMounter>> {
        None
    }

    /// The places a file picker offers. Read once, when the host is built: the desktop's
    /// user directories are a small, synchronous table.
    fn places(&mut self) -> Vec<Place> {
        Vec::new()
    }

    /// The mounted volumes a file picker offers beside the places. Read once, when the host
    /// is built, for the same reason: a mount table is a small, synchronous read.
    fn devices(&mut self) -> Vec<Device> {
        Vec::new()
    }
}

/// A platform with no wait to interrupt: a finished job waits for the next turn.
struct NoWaker;

impl Waker for NoWaker {
    fn wake(&self) {}
}

/// Step each group once: a turn's work for it, without touching the backend.
///
/// Returns the copies each group finished and the ones that failed, so a caller that
/// cannot hold the backend — one inside a wait, stepped from a modal loop — can hand them
/// over afterwards through [`Host::absorb`].
fn step_surfaces(
    surfaces: &mut [LiveSurface],
    stats: &mut RunStats,
) -> (Vec<ClipboardCopy>, Vec<(SurfaceId, String)>) {
    mark_modality(surfaces);
    let mut copies = Vec::new();
    let mut retired = Vec::new();
    for group in surfaces.iter_mut() {
        let id = group.id;
        match step_group(group, stats, &mut copies) {
            Ok(()) => negotiate_close(group),
            Err(reason) => retired.push((id, reason)),
        }
    }
    mark_modality(surfaces);
    (copies, retired)
}

/// Ask the retained author before a normal close request tears the surface down.
///
/// A forced loss (the platform destroyed the surface, or the runtime failed) does not reach
/// here: it is not vetoable and `is_closed` already says so. A cancelled request clears the
/// backend's pending flag and leaves the window running.
fn negotiate_close(group: &mut LiveSurface) {
    if group.accepted_close.is_some() || group.root.is_closed() {
        return;
    }
    let Some(reason) = group.root.take_close_request() else {
        return;
    };
    if group
        .engine
        .negotiate_close(&crate::application::CloseRequest::new(reason))
        == crate::application::CloseDecision::Accept
    {
        group.accepted_close = Some(reason);
        group.root.request_close();
    }
}

/// Mark every surface whose input should not reach its engine while a modal child is open.
///
/// The platform owns whether and how a modal child affects its parent. A compositor that
/// still delivers parent events requires the client to filter them, so this only decides
/// what the engine accepts; it does not change the native surface or compete for activation.
fn mark_modality(surfaces: &mut [LiveSurface]) {
    let mut blocked: FastSet<SurfaceId> = FastSet::default();
    for group in surfaces.iter() {
        if let Some(dialog) = group.dialog
            && dialog.modal
        {
            blocked.insert(dialog.parent);
        }
    }
    for group in surfaces {
        let externally_blocked = blocked.contains(&group.id) || group.native_blocked;
        let panels = group.engine.platform_panels();
        let panel_blocks_parent = group.panels.iter().any(|binding| {
            panels
                .iter()
                .any(|panel| panel.node == binding.node && panel.window && panel.modal)
        });
        // A native chooser is not a surface the host steps, so its input policy is carried
        // on the parent itself; folding it in here keeps one answer to "may this surface
        // take input", whoever supplies it.
        let next = externally_blocked || panel_blocks_parent;
        if next != group.blocked {
            group.root.frame_requested();
        }
        group.blocked = next;
        group.engine.set_input_blocked(externally_blocked);
        group.engine.set_parent_input_blocked(panel_blocks_parent);
    }
}

/// Drop retired and closed surfaces, then every dialog whose parent has gone.
///
/// A dialog belongs to the surface that opened it. One whose parent closed has nobody to
/// answer it, so it closes too; the chain is walked until nothing more is orphaned. Returns
/// the surfaces that left, so the app can be told about each.
fn retain_live(
    surfaces: &mut Vec<LiveSurface>,
    retired: &[(SurfaceId, String)],
    departed: &mut Vec<(SurfaceId, crate::app::CloseReason)>,
) -> Vec<SurfaceId> {
    let mut left = Vec::new();
    surfaces.retain(|group| {
        let gone = retired.iter().any(|(retired, _)| retired == &group.id)
            || group.root.is_closed()
            || group.accepted_close.is_some();
        if gone {
            left.push(group.id);
            departed.push((
                group.id,
                group
                    .accepted_close
                    .unwrap_or(crate::app::CloseReason::Platform),
            ));
        }
        !gone
    });
    loop {
        let live: FastSet<SurfaceId> = surfaces.iter().map(|group| group.id).collect();
        let mut orphans = Vec::new();
        surfaces.retain(|group| {
            let gone = group
                .dialog
                .is_some_and(|dialog| !live.contains(&dialog.parent));
            if gone {
                orphans.push(group.id);
                departed.push((group.id, crate::app::CloseReason::Parent));
            }
            !gone
        });
        if orphans.is_empty() {
            break;
        }
        left.extend(orphans);
    }
    left
}

/// Draw every remaining surface once after another left.
///
/// What a surface was showing is gone — a dialog answered the app that opened it, a window
/// closed under the pointer — and the surfaces around the hole may depend on it. Only a
/// build reads app state, so a departure is a frame request, like a finished job.
fn wake_after_departure(surfaces: &mut [LiveSurface], pending_draw: &mut bool) {
    for group in surfaces {
        group.engine.invalidate_build();
        group.root.frame_requested();
    }
    *pending_draw = true;
}

/// One group's turn: every panel takes its input, the tree builds one frame with the
/// pointer resolved across all its surfaces, and each panel then shows its part of it.
fn step_group(
    group: &mut LiveSurface,
    stats: &mut RunStats,
    copies: &mut Vec<ClipboardCopy>,
) -> Result<(), String> {
    // The panels read their queues first: a pointer crossing from the window onto a panel
    // leaves one surface and enters the other in the same batch, and only the panel's
    // queue holds the half that says where it went. The frame built below is the one that
    // has to show it, and neither surface alone can say where the pointer is.
    intake_panels(group);
    // A surface a modal dialog holds neither reads the pointer nor takes events; its frame
    // still builds, so it stays painted behind the dialog.
    let pointer = if group.blocked {
        None
    } else {
        group_pointer(group)
    };
    // A surface the platform's own move loop is moving draws from that loop's tick and
    // nowhere else: a step here would pump the queue the loop is reading.
    if group.root.moving() {
        group.engine.set_pointer_hint(pointer);
        let drew = group.root.pump_moved(&mut group.engine);
        group.engine.clear_pointer_hint();
        copies.extend(group.root.take_copies(&mut group.engine));
        if drew {
            stats.frames += 1;
        }
        step_panels(group, stats, copies);
        return Ok(());
    }
    group.engine.set_pointer_hint(pointer);
    let stepped = group.root.step(&mut group.engine);
    group.engine.clear_pointer_hint();
    copies.extend(group.root.take_copies(&mut group.engine));
    let step = stepped?;
    if step.drew {
        stats.frames += 1;
    }
    // The frame just built names the panels: bind what is new, move what moved, and let
    // each panel show its own part of it.
    reconcile_panels(group);
    step_panels(group, stats, copies);
    Ok(())
}

/// Let every panel take the input that arrived for it, before the group's frame is built.
fn intake_panels(group: &mut LiveSurface) {
    for binding in &mut group.panels {
        // A surface that cannot read its queue is retired by its own step below, which
        // fails on the same queue rather than losing the panel here.
        if let Err(reason) = binding.handle.intake(&mut group.engine) {
            log::warn!("ui-platform: a panel could not take its input: {reason}");
        }
    }
}

/// The one pointer a group's surfaces share, in the tree's coordinates.
///
/// Only a panel answers: its intake has just run, so its answer is this turn's. The root's
/// queue is read by its own step, which comes later, so its answer is last turn's — and a
/// hint is what the frame hit-tests with. Handing it that place kept a pin hovered after
/// the pointer had left: the leave's own frame was built where the pointer no longer was,
/// so its hover came out unchanged and nothing asked for another frame. The root's place
/// still reaches the frame as the event its step dispatches, which the tree keeps.
/// Panels are asked deepest-first: a flyout opened off another panel is declared after it,
/// and while the pointer is on the flyout the outer panel still remembers where it last
/// was, which would freeze the shared hover.
fn group_pointer(group: &LiveSurface) -> Option<ui_core::foundation::geom::Point> {
    group
        .panels
        .iter()
        .rev()
        .find_map(|binding| binding.handle.pointer())
}

/// Give every panel the last frame laid out a surface, and let go of the ones that left.
///
/// The frame's panel list is the truth: a binding survives only while its panel does. A
/// platform that refuses a surface does not lose the panel — the engine is told to paint
/// it in its parent instead.
fn reconcile_panels(group: &mut LiveSurface) {
    let declared: Vec<PlatformPanel> = group.engine.platform_panels().to_vec();
    let previous_count = group.panels.len();
    retain_panels(&mut group.panels, |binding| {
        declared.iter().any(|panel| panel.node == binding.node)
    });
    if group.panels.len() != previous_count {
        group.engine.request_frame();
        group.root.frame_requested();
    }
    // A panel that left the tree is not dismissed any more: declaring it again opens it.
    group
        .dismissed
        .retain(|node| declared.iter().any(|panel| panel.node == *node));
    group
        .refused
        .retain(|node| declared.iter().any(|panel| panel.node == *node));
    for panel in &declared {
        if group.dismissed.contains(&panel.node) || group.refused.contains(&panel.node) {
            continue;
        }
        let spec = popup_spec(panel, group.engine.text_scale());
        let parent = panel_surface_parent(group, panel.node);
        let presented = match panel_frame(group, panel.node) {
            Some(origin) => rebase(spec, origin),
            None => spec,
        };
        retain_panels(&mut group.panels, |binding| {
            binding.node != panel.node
                || (binding.parent == parent && binding.window == panel.window)
        });
        if let Some(index) = group
            .panels
            .iter()
            .position(|binding| binding.node == panel.node)
        {
            if group.panels[index].spec == presented {
                continue;
            }
            match group.panels[index].handle.reconfigure(presented) {
                Ok(()) => {
                    group.panels[index].spec = presented;
                    continue;
                }
                // Unsupported reconfiguration needs a fresh surface at the new request.
                Err(reason) => {
                    log::warn!("ui-platform: a panel could not be moved: {reason}");
                    group.panels.remove(index);
                }
            }
        }
        match open_panel(group, panel, spec) {
            Ok(handle) => {
                group.engine.set_panel_presentation(panel.node, true);
                group.panels.push(PanelBinding {
                    node: panel.node,
                    parent,
                    window: panel.window,
                    spec: presented,
                    handle,
                });
            }
            Err(reason) => {
                log::warn!("ui-platform: a panel has no surface: {reason}");
                group.engine.set_panel_presentation(panel.node, false);
                group.refused.insert(panel.node);
            }
        }
    }
}

/// Ask the surface that holds `node` for one of the panel's own.
fn open_panel(
    group: &mut LiveSurface,
    panel: &PlatformPanel,
    spec: PopupSpec,
) -> Result<Box<dyn SurfaceHandle>, String> {
    let node = panel.node;
    match panel_surface_parent(group, node) {
        // A panel inside a panel hangs off the outer one, so the topmost holds the grab.
        Some(outer) => {
            let Some(origin) = panel_frame(group, node) else {
                return Err("the panel that holds it has no rect".into());
            };
            match group
                .panels
                .iter_mut()
                .find(|binding| binding.node == outer)
            {
                Some(binding) => {
                    let spec = rebase(spec, origin);
                    if panel.window {
                        let title = panel.title.as_deref().unwrap_or_default();
                        match binding
                            .handle
                            .open_panel_window(node, spec, title, panel.modal)
                        {
                            Ok(handle) => Ok(handle),
                            Err(reason) => {
                                log::info!(
                                    "ui-platform: a nested window panel fell back to a popup: {reason}"
                                );
                                binding.handle.open_popup(node, spec)
                            }
                        }
                    } else {
                        binding.handle.open_popup(node, spec)
                    }
                }
                None => Err("the panel that holds it has no surface".into()),
            }
        }
        None if panel.window => {
            let title = panel.title.as_deref().unwrap_or_default();
            match group.root.open_panel_window(node, spec, title, panel.modal) {
                Ok(handle) => Ok(handle),
                Err(reason) => {
                    // A panel that only reports must not vanish because the platform has
                    // no windows: the popup form still shows it.
                    log::info!("ui-platform: a window panel fell back to a popup: {reason}");
                    group.root.open_popup(node, spec)
                }
            }
        }
        None => group.root.open_popup(node, spec),
    }
}

/// Where a panel's request is anchored: a nested panel hangs off the outer panel's surface,
/// which is placed away from the window, so its coordinates start there.
fn panel_frame(
    group: &LiveSurface,
    node: ui_core::NodeId,
) -> Option<ui_core::foundation::geom::Point> {
    let outer = panel_surface_parent(group, node)?;
    group
        .engine
        .platform_panels()
        .iter()
        .find(|panel| panel.node == outer)
        .map(|panel| crate::window::snap_surface_rect(panel.rect, group.engine.text_scale()).origin)
}

fn panel_surface_parent(group: &LiveSurface, node: ui_core::NodeId) -> Option<ui_core::NodeId> {
    let mut parent = group.engine.panel_parent(node);
    while let Some(ancestor) = parent {
        if !group.refused.contains(&ancestor) {
            return Some(ancestor);
        }
        parent = group.engine.panel_parent(ancestor);
    }
    None
}

/// The same request, with both rectangles moved into a parent panel's coordinates.
fn rebase(spec: PopupSpec, origin: ui_core::foundation::geom::Point) -> PopupSpec {
    let moved = |rect: ui_core::foundation::geom::Rect| {
        ui_core::foundation::geom::Rect::new(
            rect.origin.x - origin.x,
            rect.origin.y - origin.y,
            rect.size.w,
            rect.size.h,
        )
    };
    PopupSpec {
        rect: moved(spec.rect),
        anchor: moved(spec.anchor),
        ..spec
    }
}

/// Let each panel show the part of the frame the engine painted for it.
fn step_panels(group: &mut LiveSurface, stats: &mut RunStats, copies: &mut Vec<ClipboardCopy>) {
    let mut failed = Vec::new();
    let mut closed = Vec::new();
    for binding in &mut group.panels {
        // A panel bound after this turn's build has nothing to show yet; the build that
        // bound it also asked for the frame that will have it.
        if !group.engine.panel_painted(binding.node) {
            continue;
        }
        let step = binding.handle.step(&mut group.engine);
        if binding.handle.is_closed() {
            // The platform ended the panel — a click outside, Escape. Painting it in the
            // window now would flash it where it never was, so it stays bound-but-gone,
            // and the app is told so it can close what it declared.
            group.dismissed.insert(binding.node);
            group.engine.dismiss_panel(binding.node);
            closed.push(binding.node);
            continue;
        }
        match step {
            Ok(step) => {
                if step.drew {
                    stats.frames += 1;
                }
                copies.extend(binding.handle.take_copies(&mut group.engine));
            }
            Err(reason) => {
                log::warn!("ui-platform: a panel surface failed: {reason}");
                failed.push(binding.node);
            }
        }
    }
    for node in &failed {
        // The panel is not lost: the parent paints it from the next frame on.
        group.engine.set_panel_presentation(*node, false);
    }
    retain_panels(&mut group.panels, |binding| {
        !failed.contains(&binding.node) && !closed.contains(&binding.node)
    });
    if !failed.is_empty() || !closed.is_empty() {
        group.engine.request_frame();
        group.root.frame_requested();
    }
}

/// The loop. One per process; created by the application's platform layer.
pub struct Host {
    extensions: HostExtensions,
    tasks: Option<ui_core::tasks::TaskDriver>,
    pending_task_turn: bool,
    backend: Box<dyn Backend>,
    surfaces: Vec<LiveSurface>,
    /// Surfaces that left since the runner last asked, with why.
    departed: Vec<(SurfaceId, crate::app::CloseReason)>,
    /// The id the next surface gets; never reused, so a held id cannot name a later surface.
    /// Shared with the app-facing control so a window handle can be handed out before the
    /// host has opened the surface.
    next_surface: Rc<Cell<u64>>,
    quit: bool,
    stats: RunStats,
    /// The application's messages, and what answers them.
    channel: Option<(Box<dyn Channel>, MessageHandler)>,
    /// Outputs as of the last turn; the channel handler and the turn callback read these.
    outputs: Vec<OutputInfo>,
    /// A deadline the application set; the loop wakes for it even with nothing arriving.
    deadline: Option<Instant>,
    /// Set by anything that gave a surface work it has not drawn; see [`MessageCtx`].
    pending_draw: bool,
    /// The application's per-turn work: the loop's own context beside the same door a
    /// message handler gets, so a turn can open a surface for what a surface just asked.
    on_turn: Option<TurnHandler>,
    /// What a pressed hotkey does; it answers the same way a channel request does.
    on_hotkey: Option<HotkeyHandler>,
    /// What the user did to a tray icon; the icons themselves are the app's.
    on_tray: Option<TrayHandler>,
    /// The id the next tray icon gets; never reused, so a held id cannot name a later icon.
    next_tray: Rc<Cell<u64>>,
    /// The platform's colour-scheme source, when it has one. Polled every turn, because the
    /// host is the only party that can turn a change into a frame nobody asked for.
    theme: Option<Box<dyn crate::theme::ThemeWatcher>>,
    /// The system's reduced-motion answer, read once when the backend was opened.
    reduced_motion: Option<bool>,
    /// Background work shared by the app; a completion forces one frame.
    jobs: Jobs,
    /// Jobs completed as of the last turn.
    completed_seen: u64,
    /// The platform's thumbnail source, when it has one; a finished request forces a frame.
    thumbnails: Option<Thumbnails>,
    /// Thumbnail requests completed as of the last turn.
    thumbnails_seen: u64,
    /// The platform's file-type icons, when it has them; a finished request forces a frame.
    file_icons: Option<FileIcons>,
    /// File-icon requests completed as of the last turn.
    file_icons_seen: u64,
    /// The platform's directory lister, when it has one; a finished read forces a frame.
    listings: Option<Listings>,
    /// Listings completed as of the last turn.
    listings_seen: u64,
    /// The platform's copy, move, delete and link service, when it has one.
    file_operations: Option<FileOperations>,
    /// Operations completed as of the last turn.
    file_operations_seen: u64,
    /// The platform's classic file context menu, when its desktop has one.
    shell_menu: Option<Arc<dyn ShellMenuHost>>,
    /// The platform's recursive search, when it has one; an answer forces a frame.
    searches: Option<Searches>,
    /// Search answers as of the last turn.
    searches_seen: u64,
    /// The platform's directory watcher, when it has one; a change forces a frame.
    watches: Option<Watches>,
    /// Watch changes as of the last turn.
    watches_seen: u64,
    /// The platform's mounting of unmounted volumes, when it has one.
    volumes: Option<Volumes>,
    /// Volume list and mount completions as of the last turn.
    volumes_seen: u64,
    /// Native choosers waiting for an answer.
    choosers: ChooserQueue,
    /// The places the platform's desktop names, read once at construction.
    places: Vec<Place>,
    /// The mounted volumes the platform offers, read once at construction.
    devices: Vec<Device>,
    /// The application contract's per-turn pass: apply what the app asked for, hand it the
    /// windows that closed, and let it run its own work before the surfaces step.
    turn_hook: Option<TurnHook>,
}

type MessageHandler = Box<dyn FnMut(&mut dyn Reply, &[u8], &mut MessageCtx<'_>) -> Effect>;
type TurnHandler = Box<dyn FnMut(&mut MessageCtx<'_>, &mut LoopCtx<'_>)>;
type TurnHook = Box<dyn FnMut(&mut Host) -> Result<(), String>>;
type HotkeyHandler = Box<dyn FnMut(ShortcutId, &mut MessageCtx<'_>) -> Effect>;
type TrayHandler = Box<dyn FnMut(TrayId, TrayEvent, &mut MessageCtx<'_>) -> Effect>;

impl Host {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        let mut backend = backend;
        let extensions = HostExtensions::new(backend.extensions());
        let native_waker = backend.waker();
        let tasks = native_waker.as_ref().map(|waker| {
            let waker = Arc::clone(waker);
            ui_core::tasks::TaskDriver::new(move || waker.wake())
        });
        let waker = native_waker.unwrap_or_else(|| Arc::new(NoWaker) as Arc<dyn Waker>);
        let jobs = Jobs::new(Arc::clone(&waker));
        let thumbnails = backend
            .thumbnails()
            .map(|provider| Thumbnails::new(provider, Arc::clone(&waker)));
        let file_icons = backend
            .file_icons()
            .map(|provider| FileIcons::new(provider, Arc::clone(&waker)));
        let listings = backend
            .file_listing()
            .map(|provider| Listings::new(provider, Arc::clone(&waker)));
        let file_operations = backend
            .file_operator()
            .map(|operator| FileOperations::new(operator, Arc::clone(&waker)));
        let shell_menu = backend.shell_menu();
        let searches = backend
            .file_search()
            .map(|provider| Searches::new(provider, Arc::clone(&waker)));
        let watches = backend
            .file_watch()
            .map(|provider| Watches::new(provider, Arc::clone(&waker)));
        let volumes = backend
            .volume_mounter()
            .map(|provider| Volumes::new(provider, Arc::clone(&waker)));
        let places = backend.places();
        let devices = backend.devices();
        let theme = backend.theme_watcher();
        let reduced_motion = backend.reduced_motion();
        Self {
            extensions,
            tasks,
            pending_task_turn: false,
            jobs,
            completed_seen: 0,
            thumbnails,
            thumbnails_seen: 0,
            file_icons,
            file_icons_seen: 0,
            listings,
            listings_seen: 0,
            file_operations,
            file_operations_seen: 0,
            shell_menu,
            searches,
            searches_seen: 0,
            watches,
            watches_seen: 0,
            volumes,
            volumes_seen: 0,
            choosers: ChooserQueue::default(),
            places,
            devices,
            backend,
            surfaces: Vec::new(),
            departed: Vec::new(),
            next_surface: Rc::new(Cell::new(0)),
            quit: false,
            stats: RunStats::default(),
            channel: None,
            outputs: Vec::new(),
            deadline: None,
            pending_draw: false,
            on_turn: None,
            on_hotkey: None,
            on_tray: None,
            next_tray: Rc::new(Cell::new(0)),
            theme,
            reduced_motion,
            turn_hook: None,
        }
    }

    /// Install the application contract's per-turn pass.
    pub(crate) fn set_turn_hook(
        &mut self,
        hook: impl FnMut(&mut Host) -> Result<(), String> + 'static,
    ) {
        self.turn_hook = Some(Box::new(hook));
    }

    /// The system's reduced-motion answer, when the platform reported one at startup.
    pub fn reduced_motion(&self) -> Option<bool> {
        self.reduced_motion
    }

    /// The host's colour-scheme preference, readable from a frame that cannot poll.
    ///
    /// A platform with no watcher answers `NoPreference`; the app decides its own default.
    pub fn theme(&self) -> crate::theme::ThemeHandle {
        match &self.theme {
            Some(watcher) => watcher.handle(),
            None => crate::theme::ThemeHandle::default(),
        }
    }

    /// The process's worker. A job that finishes wakes the loop and forces one frame,
    /// so an app may read the result in `view`.
    pub fn jobs(&self) -> Jobs {
        self.jobs.clone()
    }

    /// The platform's thumbnails, when it has a thumbnail system. A finished request wakes
    /// the loop and forces one frame, exactly as a job does, so the next `view` sees it.
    pub fn thumbnails(&self) -> Option<Thumbnails> {
        self.thumbnails.clone()
    }

    /// The platform's file-type icons, when it has them. A lookup answers from the cache or
    /// queues the provider; a finished request wakes the loop and forces one frame, exactly
    /// as a thumbnail does.
    pub fn file_icons(&self) -> Option<FileIcons> {
        self.file_icons.clone()
    }

    /// The platform's directory listings, when it can read directories. A finished read
    /// wakes the loop and forces one frame, exactly as a thumbnail does.
    pub fn listings(&self) -> Option<Listings> {
        self.listings.clone()
    }

    /// The platform's file operations, when it can move files. A finished operation forces
    /// a frame, and the exit policy waits for one that is still running.
    pub fn file_operations(&self) -> Option<FileOperations> {
        self.file_operations.clone()
    }

    /// The platform's classic file context menu, when its desktop has one. The picker may
    /// merge its readable rows or host the native menu; another desktop answers `None`.
    pub fn shell_menu(&self) -> Option<Arc<dyn ShellMenuHost>> {
        self.shell_menu.clone()
    }

    /// The platform's recursive search, when it can walk directories. Each answer wakes the
    /// loop and forces one frame, so the picker's next `view` sees the matches.
    pub fn searches(&self) -> Option<Searches> {
        self.searches.clone()
    }

    /// The platform's directory watches, when it can watch one. A change wakes the loop and
    /// forces one frame, so the picker's next `view` can read the directory again.
    pub fn watches(&self) -> Option<Watches> {
        self.watches.clone()
    }

    /// The platform's mounting of volumes that are not mounted, when it can mount one. A
    /// finished list or mount wakes the loop and forces one frame, as every service does.
    pub fn volumes(&self) -> Option<Volumes> {
        self.volumes.clone()
    }

    /// The places the desktop names, in the order the platform returned them.
    pub fn places(&self) -> &[Place] {
        &self.places
    }

    /// The mounted volumes the platform offers, in the order it returned them.
    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    /// Serve the process's local channel: every message goes to `handler`, which answers
    /// through the reply path it is given.
    pub fn listen(
        &mut self,
        name: &str,
        handler: impl FnMut(&mut dyn Reply, &[u8], &mut MessageCtx<'_>) -> Effect + 'static,
    ) -> Result<(), String> {
        let channel = self.backend.listen(name)?;
        self.channel = Some((channel, Box::new(handler)));
        Ok(())
    }

    /// Wake the loop at `at` with nothing arriving; `None` drops the deadline.
    pub fn set_deadline(&mut self, at: Option<Instant>) {
        self.deadline = at;
    }

    /// The outputs as of the last turn.
    pub fn outputs(&self) -> &[OutputInfo] {
        &self.outputs
    }

    /// The user's preferred UI languages, most preferred first, as BCP-47 tags.
    ///
    /// Read from the backend rather than the environment: a platform that keeps the list in
    /// its own settings has no locale variables to read.
    pub fn languages(&self) -> Vec<String> {
        self.backend.system_languages()
    }

    /// Called once per turn: the application's own periodic work (an idle timeout, a pin a
    /// surface handed over). The context is the same one a message handler gets, because the
    /// work may open a surface.
    pub fn on_turn(
        &mut self,
        callback: impl FnMut(&mut MessageCtx<'_>, &mut LoopCtx<'_>) + 'static,
    ) {
        self.on_turn = Some(Box::new(callback));
    }

    /// A context for work between turns — startup and reload bind hotkeys through it, as a
    /// handler would.
    pub fn context(&mut self) -> MessageCtx<'_> {
        MessageCtx {
            outputs: &self.outputs,
            backend: &mut *self.backend,
            surfaces: &mut self.surfaces,
            next_surface: &self.next_surface,
            choosers: &mut self.choosers,
            pending_draw: &mut self.pending_draw,
        }
    }

    /// Called for each hotkey the backend reports, with the same context a channel handler
    /// gets: a hotkey starts a capture, which opens surfaces and reads the output list.
    pub fn on_hotkey(
        &mut self,
        handler: impl FnMut(ShortcutId, &mut MessageCtx<'_>) -> Effect + 'static,
    ) {
        self.on_hotkey = Some(Box::new(handler));
    }

    /// Bind a chord outside a message handler: the app declared it before the first turn.
    pub(crate) fn bind_hotkey(
        &mut self,
        chord: KeyChord,
        id: ShortcutId,
    ) -> Result<(), GlobalHotkeyError> {
        register_hotkey(&mut *self.backend, chord, id)
    }

    pub(crate) fn unbind_hotkey(&mut self, id: ShortcutId) {
        release_hotkey(&mut *self.backend, id);
    }

    /// Open a surface on the host's connection; the loop ticks it from then on.
    pub fn open<A: App + 'static>(
        &mut self,
        spec: SurfaceSpec,
        app: A,
        options: OpenOptions,
    ) -> Result<SurfaceId, String> {
        self.open_with(spec, options, |_| Box::new(app))
    }

    /// Open a surface whose app needs its id before the engine is built.
    pub(crate) fn open_with(
        &mut self,
        spec: SurfaceSpec,
        options: OpenOptions,
        make: impl FnOnce(SurfaceId) -> Box<dyn crate::view::App>,
    ) -> Result<SurfaceId, String> {
        let id = self.reserve_surface();
        let content = window_content(make(id), options.template);
        self.install_at(id, spec, None, content, options)?;
        Ok(id)
    }

    /// Open a surface at an id the caller reserved from the shared counter.
    ///
    /// The app-facing control allocates an id when it queues a window, so the handle it
    /// returned must name the surface the host later installs.
    pub(crate) fn open_at(
        &mut self,
        id: SurfaceId,
        spec: SurfaceSpec,
        options: OpenOptions,
        content: WindowContent,
    ) -> Result<(), String> {
        self.install_at(id, spec, None, content, options)
    }

    /// Open a dialog window belonging to `parent`; the loop ticks it from then on.
    ///
    /// The same contract as [`MessageCtx::open_dialog`], for work between turns.
    pub fn open_dialog<A: App + 'static>(
        &mut self,
        parent: SurfaceId,
        spec: SurfaceSpec,
        app: A,
        options: OpenOptions,
    ) -> Result<SurfaceId, String> {
        self.open_dialog_with(parent, spec, options, |_| Box::new(app))
    }

    /// Open a dialog whose app needs its id before the engine is built.
    pub(crate) fn open_dialog_with(
        &mut self,
        parent: SurfaceId,
        spec: SurfaceSpec,
        options: OpenOptions,
        make: impl FnOnce(SurfaceId) -> Box<dyn crate::view::App>,
    ) -> Result<SurfaceId, String> {
        let id = self.reserve_surface();
        let retained = options.template;
        self.install_dialog_at(id, parent, spec, options, move |id| {
            window_content(make(id), retained)
        })?;
        Ok(id)
    }

    /// Open a dialog at an id the caller reserved, as [`open_at`](Self::open_at) does.
    pub(crate) fn open_dialog_at(
        &mut self,
        id: SurfaceId,
        parent: SurfaceId,
        spec: SurfaceSpec,
        options: OpenOptions,
        content: WindowContent,
    ) -> Result<(), String> {
        self.install_dialog_at(id, parent, spec, options, |_| content)
    }

    fn install_dialog_at(
        &mut self,
        id: SurfaceId,
        parent: SurfaceId,
        spec: SurfaceSpec,
        options: OpenOptions,
        make: impl FnOnce(SurfaceId) -> WindowContent,
    ) -> Result<(), String> {
        let modal = spec
            .dialog_modal()
            .ok_or("a dialog surface is opened with SurfaceSpec::dialog")?;
        if !self.surfaces.iter().any(|group| group.id == parent) {
            return Err("no such surface".into());
        }
        self.install_at(id, spec, Some((parent, modal)), make(id), options)
    }

    /// The counter every window id comes from, shared with the app-facing control.
    pub(crate) fn surface_counter(&self) -> Rc<Cell<u64>> {
        Rc::clone(&self.next_surface)
    }

    fn reserve_surface(&mut self) -> SurfaceId {
        let id = SurfaceId(self.next_surface.get());
        self.next_surface.set(id.0 + 1);
        id
    }

    fn install_at(
        &mut self,
        id: SurfaceId,
        spec: SurfaceSpec,
        dialog: Option<(SurfaceId, bool)>,
        content: WindowContent,
        mut options: OpenOptions,
    ) -> Result<(), String> {
        let presentation = PresentationOptions {
            uncapped: options.uncapped,
            cpu_presenter: options.cpu_presenter,
        };
        let timing = self.backend.pointer_timing();
        let mut engine = engine_for(content, &mut options, timing)?;
        if let Some(tasks) = &self.tasks {
            engine.attach_task_poll(tasks.poller());
        }
        let mut handle = match dialog {
            None => self.backend.open_for_surface(id, spec, presentation)?,
            Some((parent, _)) => {
                let index = self
                    .surfaces
                    .iter()
                    .position(|group| group.id == parent)
                    .ok_or("no such surface")?;
                self.surfaces[index].root.open_dialog(spec, presentation)?
            }
        };
        handle.set_supersample(options.supersample);
        self.surfaces.push(LiveSurface {
            id,
            root: handle,
            dialog: dialog.map(|(parent, modal)| DialogLink { parent, modal }),
            blocked: false,
            native_blocked: false,
            panels: Vec::new(),
            dismissed: FastSet::default(),
            refused: FastSet::default(),
            accepted_close: None,
            engine,
        });
        Ok(())
    }

    /// Put an icon in the system tray, visible at once.
    ///
    /// The returned handle is the app's; dropping it takes the icon out of the tray. The
    /// platform's reason comes back when it has no tray at all or refuses the icon.
    pub fn tray(&mut self, icon: Icon) -> Result<Tray, String> {
        let id = TrayId::from_u64(self.next_tray.get());
        self.next_tray.set(id.as_u64() + 1);
        self.tray_at(id, icon)
    }

    /// Create `id`, which the app-facing control reserved when the app asked for it.
    pub(crate) fn tray_at(&mut self, id: TrayId, icon: Icon) -> Result<Tray, String> {
        let handle = self.backend.create_tray(id, icon)?;
        Ok(Tray::new(id, handle))
    }

    /// The counter every tray id comes from, shared with the app-facing control.
    pub(crate) fn tray_counter(&self) -> Rc<Cell<u64>> {
        Rc::clone(&self.next_tray)
    }

    /// Called for each tray event the backend reports, with the same context a hotkey
    /// handler gets: "Open" opens a surface, "Quit" stops the loop.
    ///
    /// A right-click both opens the icon's menu and reports [`TrayEvent::Click`], so a report
    /// is not news that the menu stayed shut.
    pub fn on_tray(
        &mut self,
        handler: impl FnMut(TrayId, TrayEvent, &mut MessageCtx<'_>) -> Effect + 'static,
    ) {
        self.on_tray = Some(Box::new(handler));
    }

    /// Ask the loop to stop after the current turn.
    pub fn quit(&mut self) {
        self.quit = true;
    }

    pub fn surface_count(&self) -> usize {
        self.surfaces.len()
    }

    /// Frames the surfaces have presented, for a scripted probe's pacing and reports.
    pub(crate) fn frames_presented(&self) -> u64 {
        self.stats.frames
    }

    /// The services the platform provides, for the app-facing context.
    pub(crate) fn services(&self) -> crate::app::Services {
        crate::app::Services {
            extensions: self.extensions.clone(),
            tasks: self.tasks.as_ref().map_or_else(
                ui_core::TaskScope::default,
                ui_core::tasks::TaskDriver::scope,
            ),
            jobs: self.jobs.clone(),
            thumbnails: self.thumbnails.clone(),
            file_icons: self.file_icons.clone(),
            listings: self.listings.clone(),
            file_operations: self.file_operations.clone(),
            shell_menu: self.shell_menu.clone(),
            searches: self.searches.clone(),
            watches: self.watches.clone(),
            volumes: self.volumes.clone(),
            places: self.places.clone(),
            devices: self.devices.clone(),
        }
    }

    pub(crate) fn capabilities(&self) -> Capabilities {
        let mut capabilities = self.backend.capabilities();
        capabilities.reduced_motion = self.reduced_motion;
        capabilities
    }

    /// The surfaces on screen, after every departure has been retired.
    pub(crate) fn surface_ids(&self) -> Vec<SurfaceId> {
        self.surfaces
            .iter()
            .filter(|group| !group.root.is_closed())
            .map(|group| group.id)
            .collect()
    }

    /// Surfaces that left since the last call, each with the reason to report.
    pub(crate) fn take_departed(&mut self) -> Vec<(SurfaceId, crate::app::CloseReason)> {
        std::mem::take(&mut self.departed)
    }

    pub(crate) fn close_surface(&mut self, id: SurfaceId) {
        if let Some(group) = self.surfaces.iter_mut().find(|group| group.id == id) {
            group.root.request_close();
        }
    }

    pub(crate) fn invalidate_surface_build(&mut self, id: SurfaceId) {
        if let Some(group) = self.surfaces.iter_mut().find(|group| group.id == id) {
            group.engine.invalidate_build();
            group.root.frame_requested();
            self.pending_draw = true;
        }
    }

    pub(crate) fn request_surface_frame(&mut self, id: SurfaceId) {
        if let Some(group) = self.surfaces.iter_mut().find(|group| group.id == id) {
            group.engine.request_frame();
            group.root.frame_requested();
            self.pending_draw = true;
        }
    }

    pub(crate) fn set_surface_min_size(&mut self, id: SurfaceId, size: Option<(u32, u32)>) {
        if let Some(group) = self.surfaces.iter_mut().find(|group| group.id == id) {
            group.root.set_min_size(size);
        }
    }

    pub(crate) fn set_surface_title(&mut self, id: SurfaceId, title: &str) {
        if let Some(group) = self.surfaces.iter_mut().find(|group| group.id == id) {
            group.root.set_title(title);
        }
    }

    pub(crate) fn set_font_stack_all(&mut self, families: &[&str]) {
        for group in &mut self.surfaces {
            group.engine.set_font_stack(families);
            group.engine.invalidate_build();
            group.root.frame_requested();
        }
        self.pending_draw |= !self.surfaces.is_empty();
    }

    pub(crate) fn register_font_all(&mut self, face: FontFace) -> Result<(), String> {
        for group in &mut self.surfaces {
            if !group
                .engine
                .register_font(&face.name, Arc::clone(&face.data))
            {
                return Err(format!("the font {} could not be registered", face.name));
            }
            group.engine.invalidate_build();
            group.root.frame_requested();
        }
        self.pending_draw |= !self.surfaces.is_empty();
        Ok(())
    }

    pub(crate) fn register_image_all(&mut self, image: ui_core::render::draw::ImageEntry) {
        for group in &mut self.surfaces {
            group.engine.register_image(image.clone());
            if group.root.add_image(&image).is_ok() {
                group.engine.invalidate_build();
                group.root.frame_requested();
            }
        }
        self.pending_draw |= !self.surfaces.is_empty();
    }

    pub(crate) fn bind_shortcut_all(&mut self, chord: KeyChord, id: ShortcutId) {
        for group in &mut self.surfaces {
            if let Some(runtime) = group.engine.legacy_mut() {
                runtime.bind_shortcut(chord, id);
            }
        }
    }

    pub(crate) fn unbind_shortcut_all(&mut self, id: ShortcutId) {
        for group in &mut self.surfaces {
            if let Some(runtime) = group.engine.legacy_mut() {
                runtime.unbind_shortcut(id);
            }
        }
    }

    pub(crate) fn set_menu_style_all(&mut self, style: crate::menu::MenuStyle) {
        for group in &mut self.surfaces {
            if let Some(runtime) = group.engine.legacy_mut() {
                runtime.set_menu_style(style.clone());
            }
            group.engine.invalidate_build();
            group.root.frame_requested();
        }
        self.pending_draw |= !self.surfaces.is_empty();
    }

    pub(crate) fn set_menu_labels_all(&mut self, labels: Option<crate::menu::TextMenuLabels>) {
        for group in &mut self.surfaces {
            if let Some(runtime) = group.engine.legacy_mut() {
                runtime.set_text_menu_labels(labels.clone());
            }
            group.engine.invalidate_build();
            group.root.frame_requested();
        }
        self.pending_draw |= !self.surfaces.is_empty();
    }

    /// Dispatch one scripted event to the oldest window.
    pub(crate) fn dispatch_first(&mut self, event: ui_core::Event) -> bool {
        let Some(group) = self.surfaces.first_mut() else {
            return false;
        };
        group.engine.dispatch(event);
        self.pending_draw = true;
        true
    }

    pub(crate) fn set_pointer_override_all(
        &mut self,
        pointer: Option<ui_core::foundation::geom::Point>,
    ) {
        for group in &mut self.surfaces {
            group.root.set_pointer_override(pointer);
            for binding in &mut group.panels {
                binding.handle.set_pointer_override(pointer);
            }
        }
    }

    pub(crate) fn dump_first(&mut self, path: &std::path::Path) {
        if let Some(group) = self.surfaces.first_mut() {
            if let Err(reason) = group.root.dump_frame(path) {
                log::warn!("ui-platform: the frame was not dumped: {reason}");
            }
        }
    }

    /// Run until `quit`, or until the backend says so. Works with no surface at all, which
    /// is what a daemon does while it waits.
    pub fn run(&mut self) -> Result<RunStats, String> {
        let result = self.pump(None, false);
        if let Some(tasks) = &mut self.tasks {
            tasks.close();
        }
        result
    }

    /// Run until `until`, until no surface is left, or until `quit`.
    ///
    /// This is the one-shot form: a command opens what it needs, runs the loop and exits when
    /// the screen is clear again.
    pub fn run_until(&mut self, until: Option<Instant>) -> Result<RunStats, String> {
        self.pump(until, true)
    }

    /// `exit_when_empty` separates a command from a daemon: the first ends when its last
    /// surface closes, the second keeps waiting with none.
    fn pump(&mut self, until: Option<Instant>, exit_when_empty: bool) -> Result<RunStats, String> {
        let mut extension_close_deadline = None;
        loop {
            if until.is_some_and(|at| Instant::now() >= at) {
                break;
            }
            // A turn first: the first frame must not wait for an event that may never come.
            self.turn()?;
            self.backend.flush();
            if self.stopped() || (exit_when_empty && self.surfaces.is_empty()) {
                self.extensions.close_all();
                if !self.extensions.is_idle() {
                    let deadline = *extension_close_deadline
                        .get_or_insert_with(|| Instant::now() + Duration::from_secs(5));
                    if Instant::now() >= deadline {
                        return Err("host extension close timed out".into());
                    }
                    self.backend.wait(Some(Duration::from_millis(1)))?;
                    continue;
                }
                if self.jobs.outstanding() == 0
                    && self
                        .file_operations
                        .as_ref()
                        .is_none_or(|operations| operations.outstanding() == 0)
                {
                    break;
                }
                // A window that closed while a save or a transfer ran must not take it with
                // it. The worker's wake ends this wait early; the timeout covers a platform
                // with no waker at all.
                self.backend.wait(Some(Duration::from_millis(50)))?;
                continue;
            }
            // A surface opened or textured during the turn has no frame yet. Waiting here
            // would hold it until unrelated input arrived, so turn once more instead.
            let pending_task_turn = std::mem::take(&mut self.pending_task_turn);
            if std::mem::take(&mut self.pending_draw)
                || pending_task_turn
                || self
                    .tasks
                    .as_ref()
                    .is_some_and(ui_core::tasks::TaskDriver::has_ready)
            {
                continue;
            }
            // Everything that had already arrived is done: only now is a sleep correct.
            let timeout = self.timeout(until);
            // A modal gesture can begin in the wait itself — a title-bar press arrives as
            // a message, not as a turn — so the rest of the loop is armed here too. The
            // shell's move loop dispatches nothing but input and `WM_TIMER`, and that
            // timer is what reaches this hook.
            // What the modal loop's steps produce is collected here and handed over once the
            // wait is over: the backend it would be handed to is the one being waited on.
            let mut copies = Vec::new();
            let mut retired = Vec::new();
            let waited = {
                let surfaces = &mut self.surfaces;
                let stats = &mut self.stats;
                let mut others = || {
                    let (stepped_copies, stepped_retired) = step_surfaces(surfaces, stats);
                    copies.extend(stepped_copies);
                    retired.extend(stepped_retired);
                };
                crate::modal::arm(&mut others);
                let waited = self.backend.wait(timeout);
                crate::modal::disarm();
                waited
            };
            self.absorb(copies, retired);
            waited?;
        }
        Ok(self.stats)
    }

    fn stopped(&self) -> bool {
        self.quit || self.backend.should_quit()
    }

    /// The nearest deadline the loop must wake for, clamped by `until`.
    fn timeout(&self, until: Option<Instant>) -> Option<Duration> {
        let now = Instant::now();
        let mut next = until;
        if let Some(at) = self.deadline {
            next = Some(next.map_or(at, |current| current.min(at)));
        }
        if let Some(at) = self.backend.next_deadline() {
            next = Some(next.map_or(at, |current| current.min(at)));
        }
        if let Some(at) = self.extensions.next_deadline() {
            next = Some(next.map_or(at, |current| current.min(at)));
        }
        for group in &self.surfaces {
            if let Some(at) = group.root.next_deadline(&group.engine) {
                next = Some(next.map_or(at, |current| current.min(at)));
            } else if group.engine.frame_due() {
                next = Some(now);
            } else if let Some(after) = group.engine.next_wake() {
                let at = now + after;
                next = Some(next.map_or(at, |current| current.min(at)));
            }
            for binding in &group.panels {
                if let Some(at) = binding.handle.next_deadline(&group.engine) {
                    next = Some(next.map_or(at, |current| current.min(at)));
                }
            }
        }
        // The scheme has no event of its own on some platforms: turn often enough to poll it.
        if self.theme.is_some() && !self.surfaces.is_empty() {
            let at = now + THEME_POLL;
            next = Some(next.map_or(at, |current| current.min(at)));
        }
        next.map(|at| at.saturating_duration_since(now))
    }

    /// One non-blocking pass: step every surface, hand over its copies, serve the clipboard.
    ///
    /// A surface that fails is retired and the loop carries on. One lost swap chain must not
    /// take the tray, the hotkeys and every other window with it — only [`Backend::wait`]
    /// still ends the process, because with no wait left there is nothing to run.
    fn turn(&mut self) -> Result<(), String> {
        self.extensions.pump();
        if let Some(mut hook) = self.turn_hook.take() {
            let result = hook(self);
            self.turn_hook = Some(hook);
            result?;
        }
        if let Some(tasks) = &mut self.tasks {
            self.pending_task_turn |= tasks.poll(64) != 0;
        }
        let mut copies = Vec::new();
        let mut retired = Vec::new();
        self.stats.turns += 1;
        // A job finished between turns: its result is app state, and only a build reads it.
        let completed = self.jobs.completed();
        if completed != self.completed_seen {
            self.completed_seen = completed;
            for group in &mut self.surfaces {
                group.engine.invalidate_build();
                group.root.frame_requested();
            }
        }
        // A thumbnail arrived; turning it into a picture is the app's view, so it needs a
        // frame for the same reason a job result does.
        if let Some(thumbnails) = &self.thumbnails {
            let done = thumbnails.publication_revision();
            if done != self.thumbnails_seen {
                self.thumbnails_seen = done;
                for group in &mut self.surfaces {
                    if group.engine.invalidate_external_dependencies() {
                        group.root.frame_requested();
                    }
                }
            }
        }
        // An icon arrived; like a thumbnail, the row that shows it is the app's view.
        if let Some(file_icons) = &self.file_icons {
            let done = file_icons.publication_revision();
            if done != self.file_icons_seen {
                self.file_icons_seen = done;
                for group in &mut self.surfaces {
                    if group.engine.invalidate_external_dependencies() {
                        group.root.frame_requested();
                    }
                }
            }
        }
        // A listing arrived; the rows it names are the app's view as well.
        if let Some(listings) = &self.listings {
            let done = listings.publication_revision();
            if done != self.listings_seen {
                self.listings_seen = done;
                for group in &mut self.surfaces {
                    if group.engine.invalidate_external_dependencies() {
                        group.root.frame_requested();
                    }
                }
            }
        }
        // A transfer progressed, asked a conflict question, or finished; the footer and the
        // conflict panel are the app's view.
        if let Some(operations) = &self.file_operations {
            let revision = operations.revision();
            if revision != self.file_operations_seen {
                self.file_operations_seen = revision;
                for group in &mut self.surfaces {
                    group.engine.invalidate_build();
                    group.root.frame_requested();
                }
            }
        }
        // A search found more entries, or stopped; the rows are the app's view.
        if let Some(searches) = &self.searches {
            let done = searches.completed();
            if done != self.searches_seen {
                self.searches_seen = done;
                for group in &mut self.surfaces {
                    group.engine.invalidate_build();
                    group.root.frame_requested();
                }
            }
        }
        // Something inside a watched directory changed; its listing is stale now.
        if let Some(watches) = &self.watches {
            let done = watches.completed();
            if done != self.watches_seen {
                self.watches_seen = done;
                for group in &mut self.surfaces {
                    group.engine.invalidate_build();
                    group.root.frame_requested();
                }
            }
        }
        // A volume list arrived or a mount finished; the sidebar and the directory it
        // names are the app's view.
        if let Some(volumes) = &self.volumes {
            let done = volumes.completed();
            if done != self.volumes_seen {
                self.volumes_seen = done;
                for group in &mut self.surfaces {
                    group.engine.invalidate_build();
                    group.root.frame_requested();
                }
            }
        }
        // The desktop's scheme moved: every window may paint in the other one, and no input
        // will arrive to say so.
        if let Some(theme) = &mut self.theme
            && theme.poll().is_some()
        {
            for group in &mut self.surfaces {
                group.engine.invalidate_build();
                group.root.frame_requested();
            }
        }
        // Before anything answers a command: a status reply or a pin placement must not use
        // yesterday's outputs.
        self.outputs = self.backend.outputs();
        // A step may start a modal gesture — a title-bar move, an OLE drag — whose message
        // loop does not return until the pointer is released. The surface is taken out of
        // the list while its step runs, so the gesture's own timer can reach the rest of
        // the process through [`modal::pump_others`](crate::modal::pump_others).
        mark_modality(&mut self.surfaces);
        let mut index = 0;
        while index < self.surfaces.len() {
            let mut group = self.surfaces.remove(index);
            let mut others = || self.pump_others();
            crate::modal::arm(&mut others);
            let stepped = step_group(&mut group, &mut self.stats, &mut copies);
            crate::modal::disarm();
            match stepped {
                Ok(()) => negotiate_close(&mut group),
                Err(reason) => retired.push((group.id, reason)),
            }
            self.surfaces.insert(index, group);
            index += 1;
        }
        for copy in copies {
            self.backend.set_clipboard_copy(copy);
        }
        if let Err(reason) = self.backend.serve_clipboard() {
            // A clipboard the desktop refused is not the desktop going away; the next turn
            // serves it again, and `wait` reports a connection that is really gone.
            log::warn!("ui-platform: the clipboard was not served: {reason}");
        }
        for (id, reason) in &retired {
            log::warn!("ui-platform: surface {id:?} was retired: {reason}");
        }
        if !retain_live(&mut self.surfaces, &retired, &mut self.departed).is_empty() {
            wake_after_departure(&mut self.surfaces, &mut self.pending_draw);
        }
        mark_modality(&mut self.surfaces);
        self.serve_choosers();
        self.serve_hotkeys();
        self.serve_tray();
        self.serve_channel();
        self.serve_turn();
        Ok(())
    }

    /// Hand every native chooser answer to the one callback waiting for it.
    ///
    /// Answers are drained from every surface before a callback runs: a callback may open
    /// the next dialog, and the surface list must not be borrowed while it does.
    fn serve_choosers(&mut self) {
        let mut answers = Vec::new();
        for group in &mut self.surfaces {
            answers.extend(group.root.chooser_events());
        }
        for (id, answer) in answers {
            let Some(pending) = self.choosers.take(id) else {
                log::warn!("ui-platform: a chooser answered with an unknown id {id:?}");
                continue;
            };
            self.release_parent(pending.parent);
            if let Some(done) = pending.done {
                // The callback runs after the queue entry is gone, so it may start another
                // chooser through the app's next turn without finding this one again.
                done(answer);
            }
        }
        self.abandon_dead_choosers();
    }

    /// Give a surface its input back and make it draw: the chooser covered part of it.
    fn release_parent(&mut self, parent: SurfaceId) {
        let released = match self.surfaces.iter_mut().find(|group| group.id == parent) {
            Some(group) => {
                group.native_blocked = false;
                group.engine.invalidate_build();
                group.root.frame_requested();
                true
            }
            None => false,
        };
        self.pending_draw |= released;
    }

    /// Answer the choosers whose parent went away while they were running.
    ///
    /// A dialog that loses its parent has nobody to answer; the portal may answer later, but
    /// its callback must still run exactly once, and the surface it would have answered for
    /// is gone. The parent's disappearance is the close the user could not give.
    fn abandon_dead_choosers(&mut self) {
        if self.choosers.pending.is_empty() {
            return;
        }
        let live: FastSet<SurfaceId> = self.surfaces.iter().map(|group| group.id).collect();
        let dead: Vec<ChooserId> = self
            .choosers
            .pending
            .iter()
            .filter(|pending| !live.contains(&pending.parent))
            .map(|pending| pending.id)
            .collect();
        if dead.is_empty() {
            return;
        }
        for id in dead {
            let Some(pending) = self.choosers.take(id) else {
                continue;
            };
            if let Some(done) = pending.done {
                done(ChooserAnswer::native(Err(ChooserError::Cancelled)));
            }
        }
    }

    /// Step every surface but the one a modal gesture is running for.
    ///
    /// The gesture's own message loop dispatches this thread's messages, so the only thing
    /// missing is the engine's turn: this is that turn without waiting and without the
    /// gesture's surface, which the platform draws from its own timer. Copies still reach
    /// the clipboard; a failing surface is retired here exactly as a turn would retire it.
    fn pump_others(&mut self) {
        let (copies, retired) = step_surfaces(&mut self.surfaces, &mut self.stats);
        self.absorb(copies, retired);
    }

    /// Hand over what a step of every surface produced, exactly as a turn would.
    ///
    /// Kept apart from the step so a caller holding the backend — one inside a wait — can
    /// run the step from a modal loop and still deliver what it collected.
    fn absorb(&mut self, copies: Vec<ClipboardCopy>, retired: Vec<(SurfaceId, String)>) {
        for copy in copies {
            self.backend.set_clipboard_copy(copy);
        }
        for (id, reason) in &retired {
            log::warn!("ui-platform: surface {id:?} was retired: {reason}");
        }
        if !retain_live(&mut self.surfaces, &retired, &mut self.departed).is_empty() {
            wake_after_departure(&mut self.surfaces, &mut self.pending_draw);
        }
        mark_modality(&mut self.surfaces);
    }

    /// Hand every hotkey the backend queued to the application's handler.
    fn serve_hotkeys(&mut self) {
        let Some(handler) = self.on_hotkey.as_mut() else {
            return;
        };
        // The ids are copied out so the backend borrow ends before the handler can open a
        // surface or read the output list through the same backend.
        let pressed = match self.backend.hotkeys() {
            Some(hotkeys) => hotkeys.poll(),
            None => return,
        };
        let mut quit = false;
        for id in pressed {
            let mut context = MessageCtx {
                outputs: &self.outputs,
                backend: &mut *self.backend,
                surfaces: &mut self.surfaces,
                next_surface: &self.next_surface,
                choosers: &mut self.choosers,
                pending_draw: &mut self.pending_draw,
            };
            if handler(id, &mut context) == Effect::Quit {
                quit = true;
            }
        }
        self.quit |= quit;
    }

    /// Hand every tray event the backend queued to the application's handler.
    ///
    /// Drained even with no handler set: an app may create its icon before it decides what a
    /// click does, and a queue nobody empties would grow for the life of the process.
    fn serve_tray(&mut self) {
        let reports = self.backend.tray_events();
        let Some(handler) = self.on_tray.as_mut() else {
            return;
        };
        let mut quit = false;
        for (id, event) in reports {
            let mut context = MessageCtx {
                outputs: &self.outputs,
                backend: &mut *self.backend,
                surfaces: &mut self.surfaces,
                next_surface: &self.next_surface,
                choosers: &mut self.choosers,
                pending_draw: &mut self.pending_draw,
            };
            if handler(id, event, &mut context) == Effect::Quit {
                quit = true;
            }
        }
        self.quit |= quit;
    }

    /// The application's own work for this turn, with the loop's context beside it.
    fn serve_turn(&mut self) {
        let Host {
            backend,
            surfaces,
            next_surface,
            outputs,
            quit,
            deadline,
            pending_draw,
            choosers,
            on_turn,
            ..
        } = self;
        let Some(callback) = on_turn.as_mut() else {
            return;
        };
        let mut context = MessageCtx {
            outputs,
            backend: &mut **backend,
            surfaces,
            next_surface: &**next_surface,
            choosers,
            pending_draw,
        };
        let mut loop_context = LoopCtx {
            quit,
            deadline,
            outputs,
        };
        callback(&mut context, &mut loop_context);
    }

    /// Answer whatever arrived on the local channel.
    fn serve_channel(&mut self) {
        let Host {
            channel,
            outputs,
            backend,
            surfaces,
            next_surface,
            quit: host_quit,
            pending_draw,
            choosers,
            ..
        } = self;
        let Some((channel, handler)) = channel.as_mut() else {
            return;
        };
        let mut quit = false;
        channel.poll(&mut |reply, bytes| {
            let mut context = MessageCtx {
                outputs,
                backend: &mut **backend,
                surfaces,
                next_surface: &**next_surface,
                choosers,
                pending_draw,
            };
            if handler(reply, bytes, &mut context) == Effect::Quit {
                quit = true;
            }
        });
        *host_quit |= quit;
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(tasks) = &mut self.tasks {
            tasks.close();
        }
    }
}

#[cfg(test)]
mod extension_tests {
    use super::*;

    #[derive(Default)]
    struct State {
        pumps: Cell<u32>,
        closes: Cell<u32>,
        idle: Cell<bool>,
        deadline: Cell<Option<Instant>>,
    }

    struct Lifecycle(Rc<State>);

    impl HostExtension for Lifecycle {
        fn pump(&self) {
            self.0.pumps.set(self.0.pumps.get() + 1);
        }

        fn next_deadline(&self) -> Option<Instant> {
            self.0.deadline.get()
        }

        fn close_all(&self) {
            self.0.closes.set(self.0.closes.get() + 1);
        }

        fn is_idle(&self) -> bool {
            self.0.idle.get()
        }
    }

    struct Service(Rc<State>);

    #[test]
    fn host_extensions_preserve_the_service_and_own_its_lifecycle() {
        let state = Rc::new(State {
            idle: Cell::new(false),
            ..State::default()
        });
        let deadline = Instant::now();
        state.deadline.set(Some(deadline));
        let service = Rc::new(Service(Rc::clone(&state)));
        let extensions = HostExtensions::new(vec![HostExtensionEntry::with_service(
            Rc::clone(&service),
            Rc::new(Lifecycle(Rc::clone(&state))),
        )]);

        assert!(
            extensions
                .get::<Service>()
                .is_some_and(|found| Rc::ptr_eq(&found, &service) && Rc::ptr_eq(&found.0, &state))
        );
        extensions.pump();
        assert_eq!(state.pumps.get(), 1);
        assert_eq!(extensions.next_deadline(), Some(deadline));
        extensions.close_all();
        assert_eq!(state.closes.get(), 1);
        assert!(!extensions.is_idle());
        state.idle.set(true);
        assert!(extensions.is_idle());
    }
}
