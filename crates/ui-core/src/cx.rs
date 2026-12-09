//! The engine's build context: this frame's facts, its routing, and its animation store.
//!
//! This layer knows nothing about styles or widgets, which is what keeps the dependency
//! direction (`ui-core` → `ui-platform` → `ui-widgets`) intact. Anything style-shaped is
//! added by a wrapper one layer up.

use crate::foundation::collections::FastMap;
use crate::foundation::geom::Point;
use crate::foundation::id::{Id, NodeId};
use crate::reactive::memo::{CachedKey, DeclCache, Dep, Entry, Recorder};
use crate::reactive::signal::{SharedSignals, Signal};
use crate::tree::Tree;
use crate::{AnimSpec, AnimStore};

use std::cell::{Cell, RefCell};
use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;

#[doc(hidden)]
pub enum HostRequest {
    Copy(crate::input::clipboard::ClipboardContent),
    NudgePointer { dx: f32, dy: f32 },
    Close,
}

/// One `SCROLL_OWNED` container's geometry for the build to read, both axes: content
/// extent, viewport size, offset, and whether a wheel moved it since the previous frame.
#[derive(Clone, Debug, Copy, PartialEq)]
pub struct ScrollGeom {
    pub id: Id,
    pub extent_w: f32,
    pub extent_h: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    /// A wheel moved it since the previous frame; an auto scrollbar fades in on it.
    pub active: bool,
}

/// The host's formula layout.
///
/// A build runs before layout, so a formula control has to turn LaTeX into a display list
/// itself; the host owns the math face, and this is the only door onto it.
pub trait MathLayout {
    /// The family a formula asks for when its caller names none, or `None` when the host
    /// has no installed face with a MATH table.
    fn default_family(&mut self) -> Option<String>;

    /// Lay `source` out with the face `family` resolves to.
    ///
    /// A source with errors comes back laid out, with one [`MathErrorMark`] per refused
    /// run; the error is reserved for a missing face or a chain failure.
    ///
    /// [`MathErrorMark`]: crate::text::formula::MathErrorMark
    fn layout(
        &mut self,
        family: &str,
        source: &str,
        size: f32,
        display: bool,
        style: Option<crate::text::formula::MathErrorStyle>,
    ) -> Result<crate::text::formula::Formula, crate::text::formula::MathError>;
}

pub use crate::input::scroll::ScrollOffset;

/// An app's request to move an engine-owned scroller, merged after the view returns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollRequest {
    pub id: Id,
    pub options: crate::input::scroll::ScrollToOptions,
}

/// A replacement a build asks an engine-owned text input to make, merged after the view
/// returns.
///
/// The engine applies it as its own edit, so it lands in the input's history, the caret is
/// placed where the caller says, and the app still receives the new buffer as
/// `Change::Text`. A control that rewrites a buffer it does not own — a list break, an
/// indent — has no other way to keep all three.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputEdit {
    /// The mounted generation and revision observed before this build.
    pub expected: Option<crate::input::edit::EditStamp>,
    /// The text input whose buffer changes.
    pub owner: Id,
    /// The bytes replaced; empty for an insertion.
    pub range: Range<usize>,
    pub text: String,
    /// Where the caret lands in the buffer the edit produces.
    pub caret: usize,
    /// The selection the edit leaves, as `(anchor, caret)` in the buffer it produces.
    /// `None` leaves a collapsed caret at `caret`; an indent keeps the lines selected.
    pub selection: Option<(usize, usize)>,
    /// A control's edit rather than the caret's: it applies to `owner` whether or not that
    /// input has focus, and moves its caret only by what the edit did.
    pub detached: bool,
}

/// A menu an app asked the engine to show for `owner`, drained after the view returns.
///
/// The engine owns the placement and the report; the app owns the rows and the state they
/// were built from, which is why a dismissal comes back as `Change::MenuClosed`.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuRequest {
    pub owner: Id,
    pub at: crate::foundation::geom::Point,
    pub items: Vec<crate::menu::MenuItem>,
}

/// New rows for a menu that is already open, e.g. after an asynchronous read answered.
///
/// The engine keeps the level in place — its position, hover and entrance — and only swaps
/// the rows, so rows that arrive late join the menu the user is looking at.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuUpdate {
    pub owner: Id,
    pub items: Vec<crate::menu::MenuItem>,
}

/// A request to show the platform's own menu for a file selection, drained after the view.
///
/// The platform's popup runs a message loop of its own that does not return until the user
/// dismisses it, so it must not run inside a build: the frame would stay unpainted and the
/// engine's own menus and panels would outlive the selection that asked for it. The host
/// runs the request after the frame presents, from its own turn.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellMenuRequest {
    pub paths: Vec<std::path::PathBuf>,
    /// The point in the surface whose menu asked for it, in that surface's own units.
    pub at: Point,
}

/// Engine facts for one build, plus the only writable door it offers.
/// Everything the engine routes this frame, as named fields: positional arguments this
/// numerous invite silent swaps, and every new fact would break every call site.
#[derive(Clone, Debug, Default)]
pub struct Routing {
    pub hovered: Option<Id>,
    pub pressed: Option<Id>,
    /// The clicked node and its ancestors, root first; empty when nothing was clicked.
    pub clicked_path: Vec<Id>,
    /// How many presses the click was part of: one for a single click, two for a double.
    pub clicks: u32,
    /// The keyboard-activated node and its ancestors, root first; empty when nothing fired.
    pub activated_path: Vec<Id>,
    /// The node a drag was released on, and its ancestors, root first.
    pub dropped_path: Vec<Id>,
    /// The node under the pointer that accepts drops, when a drag ended this frame.
    pub drop_target: Option<Id>,
    /// The node a live drag is over: it accepts what the drag offers.
    pub drag_target: Option<Id>,
    /// That node's ancestors, root first; empty when no drag is over the surface.
    pub drag_path: Vec<Id>,
    /// The MIME types the live drag offers, best first.
    pub drag_types: Option<Rc<Vec<String>>>,
    pub focused: Option<Id>,
    /// True when focus came from the keyboard, which is what a focus ring keys on.
    pub focus_visible: bool,
    /// The popup a press outside it dismissed this frame: the light-dismiss every flyout has.
    pub dismissed: Option<Id>,
    /// The chord that fired this frame and the node that declared it.
    pub shortcut: Option<(Id, crate::input::shortcut::ShortcutId)>,
    /// The buffer of the input holding the caret, on a frame that fired a shortcut. An
    /// edit is computed against this, because the app's parsed copy of the source is a
    /// frame behind the bytes the engine will apply it to.
    pub input: Option<(Id, String)>,
    /// The focused input's selection at the moment the chord fired. A burst can carry later
    /// keys before the frame answers, and their caret or selection is not what the chord asked
    /// about — an edit replacing the selection would otherwise delete whatever they selected.
    pub shortcut_selection: Option<(Id, crate::render::selection::TextSelection)>,
    /// The text input holding the caret and the caret's byte offset, when one is focused.
    pub caret: Option<(Id, usize)>,
    /// The caret's x inside the text node that draws a buffer, in that node's layout space.
    pub caret_in_text: Option<(Id, f32)>,
    /// Every text node a selection covers, each with the bytes selected in it. One entry for
    /// a selection inside a single block; several when a drag reached across blocks.
    pub selection: std::rc::Rc<[(Id, crate::render::selection::TextSelection)]>,
    /// The text input an input method is composing into, and the preedit string.
    pub preedit: Option<(Id, crate::input::ime::Preedit)>,
    pub hovered_path: Vec<Id>,
    /// Declaration paths of the components containing the hovered node, innermost first.
    pub hovered_scopes: Vec<Id>,
    /// Declaration paths of the components containing the focused node, innermost first.
    pub focused_scopes: Vec<Id>,
    /// Declaration paths of the components containing the node a drag is captured by.
    pub dragging_scopes: Vec<Id>,
    /// Declaration paths of the components containing the node a live drag is over.
    pub drag_target_scopes: Vec<Id>,
    pub pressed_path: Vec<Id>,
    pub drag_owner: Option<Id>,
    /// Whether the live press has travelled past the click threshold.
    pub drag_started: bool,
    /// Pointer movement since the previous frame; the reference accumulates it directly.
    pub drag_step: Option<Point>,
    /// Where the live press landed, in the surface's own coordinates.
    pub press_origin: Option<Point>,
    pub local: Option<Point>,
    pub disabled: Vec<Id>,
}

/// What a build compares before keeping a retained component.
#[derive(Clone)]
pub(crate) struct Reuse {
    pub parent: Id,
    pub popup: Option<crate::view::PopupAnchor>,
    pub lazy: Option<crate::view::LazyBoundary>,
    pub region: crate::tree::output::RegionId,
    pub elements: Vec<ReusedElement>,
    pub spans: Vec<std::rc::Rc<crate::tree::element::Span>>,
    pub props: Option<u64>,
    pub deps: Vec<Dep>,
    /// The retained component instance that can answer its own view.
    pub instance: Option<crate::tree::template::NodeInstance>,
    pub env: Option<std::sync::Arc<crate::env::Env>>,
    pub provided: Option<std::rc::Rc<crate::view::ProvidedEnvironment>>,
    pub output: Option<NodeId>,
    pub overlay: crate::view::ViewOverlay,
}

#[derive(Clone)]
pub(crate) struct ReusedElement {
    pub output: NodeId,
    pub template: crate::tree::template::TemplateId,
    pub key: Option<Id>,
    pub owner: Id,
    pub placement: Id,
}

pub(crate) struct BuildCheckpoint {
    pending_build_scopes: crate::foundation::collections::FastSet<Id>,
    observing_signals: bool,
    scroll: usize,
    bring: usize,
    edit: usize,
    focus: usize,
    menu: usize,
    menu_update: Option<MenuUpdate>,
    shell_menu: Option<ShellMenuRequest>,
    paste: bool,
    host: usize,
    images: usize,
    canvases: usize,
    resource_scopes: crate::foundation::collections::FastSet<Id>,
    tasks: Option<crate::tasks::TaskCheckpoint>,
    events: usize,
}

pub struct Cx<'a> {
    component_executions: Rc<Cell<usize>>,
    /// Frame serial; every node in this build sees the same value.
    frame: u64,
    width: u32,
    height: u32,
    /// Seconds since the engine's epoch; the engine ticks its clock once per frame.
    now: f64,
    /// Whole-frame step, for readers that want it. Animations use `now` only.
    dt: f32,
    scale: f32,
    pointer: Option<Point>,
    /// Held modifiers at build time; a shortcut editor shows them, an Alt-drag reads them.
    modifiers: crate::input::event::Modifiers,
    /// The clicked node's ancestor chain, root first; empty when nothing was clicked.
    clicked_path: Vec<Id>,
    /// The burst length of this frame's click: one for a single, two for a double.
    clicks: u32,
    /// The keyboard-activated node's ancestor chain, root first.
    activated_path: Vec<Id>,
    /// The drag-release chain, root first.
    dropped_path: Vec<Id>,
    /// The node a drag was released onto, when it accepts drops.
    drop_target: Option<Id>,
    /// The node a live drag is over, when it accepts what the drag offers.
    drag_target: Option<Id>,
    /// That node's ancestors, root first.
    drag_path: Vec<Id>,
    /// The MIME types the live drag offers.
    drag_types: Option<Rc<Vec<String>>>,
    /// Every node folded as inert this frame; normally empty.
    disabled: Vec<Id>,
    /// Inertness declared by the containers a build is currently inside.
    ///
    /// The committed `disabled` set describes last frame's tree, so a control that a build
    /// just re-enabled would still read itself as inert. A container folds its own
    /// declaration into this scope while building its children, which lets a control's
    /// look follow this frame's tree without waiting for the commit.
    inherited_disabled: bool,
    hovered: Option<Id>,
    pressed: Option<Id>,
    focused: Option<Id>,
    focus_visible: bool,
    dismissed: Option<Id>,
    shortcut: Option<(Id, crate::input::shortcut::ShortcutId)>,
    input: Option<(Id, String)>,
    shortcut_selection: Option<(Id, crate::render::selection::TextSelection)>,
    caret: Option<(Id, usize)>,
    caret_in_text: Option<(Id, f32)>,
    selection: Rc<[(Id, crate::render::selection::TextSelection)]>,
    /// The selection a live composition began with; reveal is cut from it, not the
    /// live one, so the bytes under the composition do not change look.
    reveal: Option<(Id, crate::render::selection::TextSelection)>,
    preedit: Option<(Id, crate::input::ime::Preedit)>,
    /// Scroll geometry per `SCROLL_OWNED` container, both axes.
    scrolls: Vec<ScrollGeom>,
    /// Offsets the app asked to write this frame, shared across reborrows.
    scroll_req: Rc<RefCell<Vec<ScrollRequest>>>,
    /// Nodes the build asked to keep visible, resolved once geometry is known.
    bring_req: Rc<RefCell<Vec<Id>>>,
    /// Edits the build asked an engine-owned input to make, shared across reborrows.
    edit_req: Rc<RefCell<Vec<InputEdit>>>,
    editors: Rc<[(Id, crate::input::edit::EditStamp)]>,
    edit_results: Rc<[crate::input::edit::InputEditResult]>,
    /// Focus the build asked for, applied once the declaration names the node.
    focus_req: Rc<RefCell<Vec<Id>>>,
    /// Menus the build asked the engine to show, applied after this declaration is laid out.
    menu_req: Rc<RefCell<Vec<MenuRequest>>>,
    /// Rows that answered late for the open menu, swapped in without reopening it.
    menu_update_req: Rc<RefCell<Option<MenuUpdate>>>,
    /// The platform's own menu for a file selection, which only the host can run.
    shell_menu_req: Rc<RefCell<Option<ShellMenuRequest>>>,
    /// Whether the build asked the clipboard for a paste; the answer arrives as an event.
    paste_req: Rc<Cell<bool>>,
    host_requests: Rc<RefCell<Vec<HostRequest>>>,
    /// Pictures the build produced, keyed by their stable texture id.
    ///
    /// A content that rasterizes at the drawn size mints a new one when the pin zooms, and
    /// only a build knows the zoom; the engine drains these after the view returns.
    image_req: Rc<RefCell<Vec<(Id, crate::render::draw::ImageEntry)>>>,
    /// Canvases the build wants painted: content at its own resolution, kept on the GPU
    /// between frames. Drained with the pictures, after the view returns.
    canvas_req: Rc<RefCell<Vec<(Id, crate::render::draw::Canvas)>>>,
    resource_scopes: Rc<RefCell<crate::foundation::collections::FastSet<Id>>>,
    retained_images: Rc<RefCell<Option<Vec<crate::render::draw::ImageEntry>>>>,
    retained_canvases: Rc<RefCell<Option<Vec<crate::render::draw::Canvas>>>>,
    hovered_path: Vec<Id>,
    /// Declaration paths of the components containing the hovered node, innermost first.
    ///
    /// A template cannot name its own routing id, so hover reaches it through the path the
    /// reconciler gives its component.
    hovered_scopes: Vec<Id>,
    /// Declaration paths of the components containing the focused node, innermost first.
    focused_scopes: Vec<Id>,
    /// Declaration paths of the components containing the node a drag is captured by.
    dragging_scopes: Vec<Id>,
    /// Declaration paths of the components containing the node a live drag is over.
    drag_target_scopes: Vec<Id>,
    pressed_path: Vec<Id>,
    drag_owner: Option<Id>,
    /// Whether the live press has travelled past the click threshold.
    drag_started: bool,
    /// Pointer movement since the previous event while a drag is live.
    drag_step: Option<Point>,
    /// Where the live press landed, in the surface's own coordinates: the fixed end of a
    /// drag, so a control measures `pointer - press_origin` instead of accumulating steps.
    press_origin: Option<Point>,
    /// The pointer in the pressed node's own space, when a press is live.
    ///
    /// A control cannot compute its own value from a surface point: only the node that was
    /// hit knows where the finger is inside it.
    local: Option<Point>,
    anim: &'a mut AnimStore,
    /// Dependency frames for the declaration cache; shared by every reborrow.
    rec: Rc<RefCell<Recorder>>,
    /// The cache itself, when a frame is building under one.
    cache: Option<&'a mut DeclCache>,
    /// The signal store this build keeps component state in, when the host attached one.
    signals: Option<SharedSignals>,
    signal_tree: Option<crate::reactive::signal::ReactiveTreeId>,
    signal_observation: Option<crate::reactive::signal::SignalObservation>,
    /// Retained components a build may keep instead of declaring, keyed by declaration
    /// path; installed by the reconciler for the duration of one build.
    reuse: Option<FastMap<Id, Reuse>>,

    /// Declaration paths whose component recipes are waiting to rebuild.
    pending_build_scopes: crate::foundation::collections::FastSet<Id>,
    /// The declaration path of the component being built; signal keys derive from it.
    scope: Id,
    task_mounts: Option<Rc<crate::tasks::MountedTasks>>,
    event_runtime: Option<Rc<crate::view::EventRuntime>>,
    task_override: Option<crate::TaskScope>,
    component_inputs: crate::view::ComponentInputs,
    identity_parent: Option<Id>,
    /// Entries on the validation stack; a key met twice means the graph has a loop.
    visiting: crate::foundation::collections::FastSet<Id>,
    /// The engine's text measurer, when the host has one: a build may size a label
    /// before layout runs, which is how an outline cuts its notch.
    measure: Option<Rc<RefCell<dyn crate::TextMeasure>>>,
    /// The host's formula layout, when the host has a math face: a build turns LaTeX into
    /// the display list the layout then sizes.
    math: Option<Rc<RefCell<dyn crate::MathLayout>>>,
    /// The host's structural editing, over the same faces that paint the formula.
    math_edit: Option<Rc<RefCell<dyn crate::MathEdit>>>,
    /// The retained tree, for a build that needs last frame's geometry.
    tree: Option<&'a Tree>,
    /// Context layers installed by providers on the declaration stack.
    pub(crate) env: Option<std::sync::Arc<crate::env::Env>>,
    /// The resolver the reconciler calls after a declaration is taken, before inline
    /// declarations are applied. `ui-core` never interprets a stylesheet itself.
    style_resolver: Option<crate::style::SharedStyleResolver>,
    /// The root environment snapshot a style pass inherits when a node has none.
    style_env: Option<std::sync::Arc<crate::env::Env>>,
}

impl<'a> Cx<'a> {
    /// Assemble a context; the engine is the only intended caller.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        anim: &'a mut AnimStore,
        frame: u64,
        width: u32,
        height: u32,
        now: f64,
        dt: f32,
        scale: f32,
        pointer: Option<Point>,
    ) -> Self {
        Self {
            component_executions: Rc::new(Cell::new(0)),
            frame,
            width,
            height,
            now,
            dt,
            scale,
            pointer,
            modifiers: crate::input::event::Modifiers::default(),
            hovered: None,
            pressed: None,
            clicked_path: Vec::new(),
            clicks: 0,
            activated_path: Vec::new(),
            dropped_path: Vec::new(),
            drop_target: None,
            drag_target: None,
            drag_path: Vec::new(),
            drag_types: None,
            focused: None,
            focus_visible: false,
            dismissed: None,
            shortcut: None,
            input: None,
            shortcut_selection: None,
            caret: None,
            caret_in_text: None,
            selection: Rc::from([]),
            reveal: None,
            preedit: None,
            scrolls: Vec::new(),
            scroll_req: Rc::new(RefCell::new(Vec::new())),
            bring_req: Rc::new(RefCell::new(Vec::new())),
            edit_req: Rc::new(RefCell::new(Vec::new())),
            editors: Rc::from([]),
            edit_results: Rc::from([]),
            focus_req: Rc::new(RefCell::new(Vec::new())),
            menu_req: Rc::new(RefCell::new(Vec::new())),
            menu_update_req: Rc::new(RefCell::new(None)),
            shell_menu_req: Rc::new(RefCell::new(None)),
            paste_req: Rc::new(Cell::new(false)),
            host_requests: Rc::new(RefCell::new(Vec::new())),
            image_req: Rc::new(RefCell::new(Vec::new())),
            canvas_req: Rc::new(RefCell::new(Vec::new())),
            resource_scopes: Rc::new(RefCell::new(
                crate::foundation::collections::FastSet::default(),
            )),
            retained_images: Rc::new(RefCell::new(None)),
            retained_canvases: Rc::new(RefCell::new(None)),
            hovered_path: Vec::new(),
            hovered_scopes: Vec::new(),
            focused_scopes: Vec::new(),
            dragging_scopes: Vec::new(),
            drag_target_scopes: Vec::new(),
            pressed_path: Vec::new(),
            drag_owner: None,
            drag_started: false,
            drag_step: None,
            press_origin: None,
            local: None,
            disabled: Vec::new(),
            inherited_disabled: false,
            anim,
            rec: Rc::new(RefCell::new(Recorder::default())),
            cache: None,
            signals: None,
            signal_tree: None,
            signal_observation: None,
            reuse: None,
            pending_build_scopes: crate::foundation::collections::FastSet::default(),
            scope: crate::tree::template::ROOT_SCOPE,
            task_mounts: None,
            event_runtime: None,
            task_override: None,
            component_inputs: crate::view::ComponentInputs::default(),
            identity_parent: None,
            visiting: crate::foundation::collections::FastSet::default(),
            measure: None,
            math: None,
            math_edit: None,
            tree: None,
            env: None,
            style_resolver: None,
            style_env: None,
        }
    }

    /// Share the layout's own measurer with this build, so a widget may size text early.
    pub fn attach_measure(&mut self, measure: Rc<RefCell<dyn crate::TextMeasure>>) {
        self.measure = Some(measure);
    }

    /// The size `block` takes wrapped at `max_width`, measured the way layout will measure it.
    ///
    /// `None` when the host supplied no measurer (tests, headless layout): a caller must then
    /// fall back to something it can derive without text, not invent a width.
    pub fn text_size(
        &self,
        block: &crate::text::TextBlock,
        max_width: f32,
    ) -> Option<crate::foundation::geom::Size> {
        let measure = self.measure.as_ref()?;
        // A held borrow means paint is mid-flight; measuring is an optimisation, not a need.
        let mut measure = measure.try_borrow_mut().ok()?;
        Some(measure.measure(block, max_width))
    }

    /// The layout `block` takes wrapped at `max_width`, for a caller that needs the line
    /// baseline as well as the size — an inline object aligns on that baseline.
    pub fn text_layout(
        &self,
        block: &crate::text::TextBlock,
        max_width: f32,
    ) -> Option<std::sync::Arc<crate::text::InlineLayout>> {
        let measure = self.measure.as_ref()?;
        let mut measure = measure.try_borrow_mut().ok()?;
        Some(measure.layout(block, max_width))
    }

    /// Share the host's formula layout with this build.
    pub fn attach_math(&mut self, math: Rc<RefCell<dyn crate::MathLayout>>) {
        self.math = Some(math);
    }

    /// Share the host's structural formula editing with this build.
    pub fn attach_math_edit(&mut self, edit: Rc<RefCell<dyn crate::MathEdit>>) {
        self.math_edit = Some(edit);
    }

    /// Run `f` against the host's editing, when it has one and paint is not mid-flight.
    pub fn with_math_edit<R>(&self, f: impl FnOnce(&mut dyn crate::MathEdit) -> R) -> Option<R> {
        let edit = self.math_edit.as_ref()?;
        let mut edit = edit.try_borrow_mut().ok()?;
        Some(f(&mut *edit))
    }

    /// The family a formula uses when its caller names none.
    ///
    /// `None` when the host supplied no math layout or has no math face: a formula control
    /// then draws its source instead of an empty box.
    pub fn math_family(&self) -> Option<String> {
        let math = self.math.as_ref()?;
        // A held borrow means paint is mid-flight; the source text is the fallback.
        let mut math = math.try_borrow_mut().ok()?;
        math.default_family()
    }

    /// `source` laid out as a formula, for a node that will paint it.
    ///
    /// `style` colours the runs the parser refuses; without one they are marked in the
    /// formula's own ink.
    pub fn math_layout(
        &self,
        family: &str,
        source: &str,
        size: f32,
        display: bool,
        style: Option<crate::text::formula::MathErrorStyle>,
    ) -> Result<crate::text::formula::Formula, crate::text::formula::MathError> {
        let Some(math) = self.math.as_ref() else {
            return Err(crate::text::formula::MathError::NoFace);
        };
        // A held borrow means paint is mid-flight; the control falls back to its source text.
        let Ok(mut math) = math.try_borrow_mut() else {
            return Err(crate::text::formula::MathError::NoFace);
        };
        math.layout(family, source, size, display, style)
    }

    /// Build under a declaration cache, so subtrees whose facts held can be reused.
    pub fn attach_cache(&mut self, cache: &'a mut DeclCache) {
        self.cache = Some(cache);
    }

    /// Share the store templates keep their state in.
    ///
    /// Without one, `use_signal` panics: a component that asks for instance state must be
    /// built by a host that has a store to keep it in.
    pub fn attach_signals(&mut self, store: SharedSignals) {
        if self
            .signals
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, &store))
        {
            return;
        }
        self.signal_observation = None;
        if self.signal_tree.is_some() {
            self.rec = Rc::new(RefCell::new(Recorder::default()));
        }
        self.signal_tree = None;
        self.signals = Some(store);
    }

    pub(crate) fn bind_signal_tree(&mut self, tree: crate::reactive::signal::ReactiveTreeId) {
        if self.signal_tree != Some(tree) {
            self.signal_observation = None;
            if self.signal_tree.is_some() {
                self.rec = Rc::new(RefCell::new(Recorder::default()));
            }
            self.signal_tree = Some(tree);
        }
        self.begin_signals_build();
    }

    /// Whether a signal write has queued this component scope for rebuild.
    #[deprecated(note = "use has_pending_build_scope")]
    pub fn scope_is_dirty(&self, path: Id) -> bool {
        self.has_pending_build_scope(path)
    }

    pub fn has_pending_build_scope(&self, path: Id) -> bool {
        self.pending_build_scopes.contains(&path)
    }

    /// Close active observation without removing the retained tree's subscribers.
    pub(crate) fn finish_signals_build(&mut self) {
        self.signal_observation = None;
    }

    pub(crate) fn take_signal_observation(
        &mut self,
    ) -> Option<crate::reactive::signal::SignalObservation> {
        self.signal_observation.take()
    }

    /// Attribute this build's signal reads to its recorder, even when the same
    /// context built an earlier frame.
    pub(crate) fn begin_signals_build(&mut self) {
        if self.signal_observation.is_none()
            && let (Some(store), Some(tree)) = (&self.signals, self.signal_tree)
        {
            self.signal_observation = Some(crate::reactive::signal::SignalObservation::new(
                store.clone(),
                tree,
                &self.rec,
            ));
        }
    }

    /// Install the style pass and the root environment it inherits from.
    ///
    /// The resolver is engine-facing: a build never calls it, and the reconciler runs it
    /// on the retained tree after reconcile. Passing `None` leaves the tree with only the
    /// inline declarations the view builders wrote.
    pub fn attach_style_resolver(
        &mut self,
        resolver: Option<crate::style::SharedStyleResolver>,
        env: Option<std::sync::Arc<crate::env::Env>>,
    ) {
        self.style_resolver = resolver;
        self.style_env = env;
    }

    pub(crate) fn style_resolver(&self) -> Option<&dyn crate::style::StyleResolver> {
        self.style_resolver.as_deref()
    }

    pub(crate) fn style_env(&self) -> Option<&std::sync::Arc<crate::env::Env>> {
        self.style_env.as_ref()
    }

    /// Run `f` with one inherited context layer, restoring the outer chain afterwards.
    pub fn with_env<R>(
        &mut self,
        env: std::sync::Arc<crate::env::Env>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let outer = self.env.replace(env);
        let result = f(self);
        self.env = outer;
        result
    }

    pub(crate) fn set_env(&mut self, env: Option<std::sync::Arc<crate::env::Env>>) {
        self.env = env;
    }

    pub(crate) fn set_scope(&mut self, scope: Id) {
        self.scope = scope;
    }

    pub(crate) fn restore_env(&mut self, env: Option<std::sync::Arc<crate::env::Env>>) {
        self.env = env;
    }

    /// The host's translation source, when one is installed.
    pub fn translations(&self) -> Option<&dyn crate::TranslationSource> {
        self.env
            .as_deref()?
            .property::<std::sync::Arc<dyn crate::TranslationSource>>()
            .map(|source| source.as_ref())
    }

    /// The innermost inherited property of type `T`, when a provider installed one.
    pub fn context<T: 'static>(&self) -> Option<&T> {
        self.env.as_deref()?.property::<T>()
    }

    /// A provider value in force here, read live in the calling scope's name.
    ///
    /// A provider stores the signal the author owns, so this reports the value as it
    /// stands and records the read: a scope that branched on the preference runs again
    /// when it is written, while a scope that only resolved roles does not.
    pub fn preference<T: Clone + 'static>(&self) -> Option<T> {
        let env = self.env.as_deref()?;
        if let Some(signal) = env.property::<crate::reactive::signal::Signal<T>>() {
            return Some(signal.get());
        }
        env.property::<T>().cloned()
    }

    /// The theme in force here, recorded as a read of the calling scope.
    pub fn theme(&self) -> Option<crate::view::ThemePreference> {
        self.preference()
    }

    /// The motion preference in force here, recorded as a read of the calling scope.
    pub fn motion(&self) -> Option<crate::view::MotionPreference> {
        self.preference()
    }

    /// The language preference in force here, recorded as a read of the calling scope.
    pub fn language(&self) -> Option<crate::view::LanguagePreference> {
        self.preference()
    }

    pub(crate) fn record_component_execution(&mut self) {
        self.component_executions
            .set(self.component_executions.get() + 1);
    }

    #[doc(hidden)]
    pub fn component_executions(&self) -> usize {
        self.component_executions.get()
    }

    /// Open a component's dependency scope during view construction.
    pub(crate) fn begin_component(&mut self) {
        self.resource_scopes.borrow_mut().insert(self.scope);
        self.rec.borrow_mut().begin_component_at(self.scope);
    }

    /// Close the innermost component scope and return what it and its subtree read.
    pub(crate) fn end_component(
        &mut self,
        omit_signals: bool,
    ) -> crate::reactive::memo::ScopeReads {
        self.rec.borrow_mut().end_component(omit_signals)
    }

    /// Keep root-function reads separate from the returned component: only a full
    /// build can replay the function, even when the component can rebuild itself.
    pub(crate) fn take_root_signals(&mut self) -> Vec<Dep> {
        self.rec
            .borrow_mut()
            .take_root_signals()
            .into_iter()
            .map(|(id, version)| Dep::Signal(id, version))
            .collect()
    }

    #[doc(hidden)]
    pub fn has_root_external_dependencies(&self) -> bool {
        self.rec.borrow().has_root_external_dependencies()
    }

    /// The other facts the root function read before any component scope opened.
    pub(crate) fn take_root_deps(&mut self) -> Vec<Dep> {
        self.rec.borrow_mut().take_root_deps()
    }

    /// Whether this frame's snapshot answers any of these facts differently.
    ///
    /// Signals are left to the store's queue; every other fact is re-answered by building
    /// again, which is how a routing change finds the scopes that read it.
    pub(crate) fn snapshot_moved(&mut self, deps: &[Dep]) -> bool {
        let now = self.now;
        deps.iter()
            .any(|dep| dep.is_snapshot() && !self.dep_holds(dep, now))
    }

    /// Install the retained components this build may keep instead of declaring.
    pub(crate) fn install_reuse(&mut self, reuse: FastMap<Id, Reuse>) {
        self.reuse = Some(reuse);
    }

    /// Install the dirty declaration paths for this build.
    pub(crate) fn install_pending_build_scopes(
        &mut self,
        pending: crate::foundation::collections::FastSet<Id>,
    ) {
        self.pending_build_scopes = pending;
    }

    /// Access the build's signal store, for the reconciler's dirty queue.
    pub(crate) fn signals(&self) -> Option<&SharedSignals> {
        self.signals.as_ref()
    }

    /// The retained component instance at `path`, for a template that can answer its own view.
    pub(crate) fn reuse_instance(&self, path: Id) -> Option<crate::tree::template::NodeInstance> {
        self.reuse
            .as_ref()?
            .get(&path)
            .and_then(|facts| facts.instance.clone())
    }

    pub(crate) fn reuse_facts(&self, path: Id) -> Option<Reuse> {
        self.reuse.as_ref()?.get(&path).cloned()
    }

    pub(crate) fn rebuild_shared_output(&mut self, path: Id) {
        let Some(output) = self.reuse_facts(path).and_then(|facts| facts.output) else {
            return;
        };
        if let Some(reuse) = &self.reuse {
            self.pending_build_scopes.extend(
                reuse
                    .iter()
                    .filter(|(_, facts)| facts.output == Some(output))
                    .map(|(path, _)| *path),
            );
        }
    }

    pub(crate) fn clear_reuse(&mut self) {
        self.reuse = None;
    }

    pub(crate) fn renew_subtree_tasks(&mut self, ancestor: Id) {
        let (Some(reuse), Some(mounts)) = (&self.reuse, &self.task_mounts) else {
            return;
        };
        for path in reuse.keys().copied() {
            let mut current = path;
            loop {
                if current == ancestor {
                    mounts.renew(path);
                    self.pending_build_scopes.insert(path);
                    break;
                }
                let Some(scope) = reuse.get(&current) else {
                    break;
                };
                current = scope.parent;
            }
        }
    }

    pub(crate) fn checkpoint_build(&self) -> BuildCheckpoint {
        BuildCheckpoint {
            pending_build_scopes: self.pending_build_scopes.clone(),
            observing_signals: self.signal_observation.is_some(),
            scroll: self.scroll_req.borrow().len(),
            bring: self.bring_req.borrow().len(),
            edit: self.edit_req.borrow().len(),
            focus: self.focus_req.borrow().len(),
            menu: self.menu_req.borrow().len(),
            menu_update: self.menu_update_req.borrow().clone(),
            shell_menu: self.shell_menu_req.borrow().clone(),
            paste: self.paste_req.get(),
            host: self.host_requests.borrow().len(),
            images: self.image_req.borrow().len(),
            canvases: self.canvas_req.borrow().len(),
            resource_scopes: self.resource_scopes.borrow().clone(),
            tasks: self.task_mounts.as_ref().map(|mounts| mounts.checkpoint()),
            events: self
                .event_runtime
                .as_ref()
                .map_or(0, |events| events.checkpoint()),
        }
    }

    pub(crate) fn rollback_build(&mut self, checkpoint: BuildCheckpoint) {
        if let Some(events) = &self.event_runtime {
            events.rollback(checkpoint.events);
        }
        self.scroll_req.borrow_mut().truncate(checkpoint.scroll);
        self.bring_req.borrow_mut().truncate(checkpoint.bring);
        self.edit_req.borrow_mut().truncate(checkpoint.edit);
        self.focus_req.borrow_mut().truncate(checkpoint.focus);
        self.menu_req.borrow_mut().truncate(checkpoint.menu);
        *self.menu_update_req.borrow_mut() = checkpoint.menu_update;
        *self.shell_menu_req.borrow_mut() = checkpoint.shell_menu;
        self.paste_req.set(checkpoint.paste);
        self.host_requests.borrow_mut().truncate(checkpoint.host);
        self.image_req.borrow_mut().truncate(checkpoint.images);
        self.canvas_req.borrow_mut().truncate(checkpoint.canvases);
        *self.resource_scopes.borrow_mut() = checkpoint.resource_scopes;
        if let (Some(mounts), Some(tasks)) = (&self.task_mounts, checkpoint.tasks) {
            mounts.rollback(tasks);
        }
        self.clear_reuse();
        self.pending_build_scopes.clear();
        self.finish_signals_build();
    }

    pub(crate) fn rollback_build_region(&mut self, mut checkpoint: BuildCheckpoint) {
        let pending = std::mem::take(&mut checkpoint.pending_build_scopes);
        let observing_signals = checkpoint.observing_signals;
        self.rollback_build(checkpoint);
        self.pending_build_scopes = pending;
        if observing_signals {
            self.begin_signals_build();
        }
    }

    pub(crate) fn commit_build(&self, _checkpoint: BuildCheckpoint) {
        if let Some(events) = &self.event_runtime {
            events.commit();
        }
        if let Some(mounts) = &self.task_mounts {
            mounts.commit();
        }
    }

    /// Whether the component at `path` may keep its retained subtree.
    ///
    /// The retained value must compare equal to the new props, and every fact the
    /// subtree read last time must still hold. A reused component's readings are
    /// attributed to the enclosing component, so skipping it cannot hide a
    /// descendant's change from an ancestor.
    pub(crate) fn reuse(
        &mut self,
        path: Id,
        props: Option<u64>,
        equal: impl FnOnce() -> bool,
    ) -> bool {
        if props.is_none() || !equal() {
            return false;
        }
        let Some(facts) = self.reuse.as_ref().and_then(|map| map.get(&path)).cloned() else {
            return false;
        };
        let same_env = match (&facts.env, &self.env) {
            (None, None) => true,
            (Some(previous), Some(current)) => std::sync::Arc::ptr_eq(previous, current),
            _ => false,
        };
        if !same_env
            || self.has_pending_build_scope(path)
            || facts.props != props
            || !self.deps_hold(&facts.deps)
        {
            return false;
        }
        let omit_signals = facts
            .instance
            .as_ref()
            .is_some_and(crate::tree::template::NodeInstance::can_rebuild);
        self.rec.borrow_mut().absorb(&facts.deps, omit_signals);
        true
    }

    fn deps_hold(&mut self, deps: &[Dep]) -> bool {
        let now = self.now;
        deps.iter().all(|dep| self.dep_holds(dep, now))
    }

    /// The declaration path of the component currently being built.
    pub fn scope(&self) -> Id {
        self.scope
    }

    /// Tasks owned by this logical mount, retained across rebuilds and cancelled
    /// on removal. Start persistent work in on_mount rather than every view.
    pub fn tasks(&self) -> crate::TaskScope {
        self.task_override.clone().unwrap_or_else(|| {
            self.task_mounts
                .as_ref()
                .map_or_else(crate::TaskScope::default, |mounts| mounts.scope(self.scope))
        })
    }

    pub(crate) fn attach_events(&mut self, events: Rc<crate::view::EventRuntime>) {
        self.event_runtime = Some(events);
    }

    pub(crate) fn prepare_events(&self, path: Id) -> Option<crate::view::EventBindings> {
        self.event_runtime
            .as_ref()
            .map(|events| events.prepare(path))
    }

    pub(crate) fn stage_events(&self, bindings: crate::view::EventBindings) {
        match &self.event_runtime {
            Some(events) => events.stage(bindings),
            None => log::error!("event candidate has no attached runtime"),
        }
    }

    pub(crate) fn attach_task_mounts(&mut self, mounts: Rc<crate::tasks::MountedTasks>) {
        self.task_mounts = Some(mounts);
    }

    /// A local state cell keyed by the current declaration scope and `key`.
    ///
    /// The returned handle is typed and compares by identity. Repeating the key
    /// with the same type reuses the cell; the type tag in the key prevents a
    /// `State<bool>` from aliasing a `Memo<bool>` with the same name.
    pub fn state<T: 'static>(
        &mut self,
        key: impl Hash + 'static,
        init: impl FnOnce() -> T,
    ) -> crate::reactive::signal::State<T> {
        let Some(store) = self.signals.clone() else {
            panic!("state needs a signal store: call Cx::attach_signals before building");
        };
        crate::reactive::signal::State::new(&store, self.signal_scope(), key, init)
    }

    /// A memo cell keyed by the current declaration scope and `key`.
    ///
    /// The closure runs when the cell is first created and re-runs only when a
    /// signal it read changed. An unchanged result does not dirty its readers.
    pub fn memo<T: Clone + PartialEq + 'static>(
        &mut self,
        key: impl Hash + 'static,
        compute: impl Fn() -> T + 'static,
    ) -> crate::reactive::signal::Memo<T> {
        let Some(store) = self.signals.clone() else {
            panic!("memo needs a signal store: call Cx::attach_signals before building");
        };
        crate::reactive::signal::Memo::new(&store, self.signal_scope(), key, compute)
    }

    /// Request a full build of the current retained tree.
    pub fn invalidate_build(&mut self) {
        if let Some(cache) = self.cache.as_deref_mut() {
            cache.clear();
        }
        if let (Some(store), Some(tree)) = (&self.signals, self.signal_tree) {
            store.borrow_mut().invalidate_build(tree);
        }
    }

    fn signal_scope(&self) -> Id {
        self.signal_tree
            .map_or(self.scope, |tree| tree.scope(self.scope))
    }

    /// Build `f` as the component at `path`, restoring the outer scope afterwards.
    pub fn with_scope<R>(&mut self, path: Id, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = std::mem::replace(&mut self.scope, path);
        let result = f(self);
        self.scope = outer;
        result
    }

    pub(crate) fn with_retired_scope(&mut self, path: Id, unmount: impl FnOnce(&mut Self)) {
        let _observation = self.observe_signals();
        let _pause = self.pause_recording();
        let images = self.image_req.borrow().len();
        let canvases = self.canvas_req.borrow().len();
        let tasks = self.task_override.replace(crate::TaskScope::closed());
        self.with_scope(path, unmount);
        self.task_override = tasks;
        self.image_req.borrow_mut().truncate(images);
        self.canvas_req.borrow_mut().truncate(canvases);
    }

    pub(crate) fn with_mounted_scope(&mut self, path: Id, mount: impl FnOnce(&mut Self)) {
        let _pause = self.pause_recording();
        self.with_scope(path, mount);
    }

    pub(crate) fn pause_recording(&self) -> crate::reactive::memo::RecordingPause {
        crate::reactive::memo::RecordingPause::new(self.rec.clone())
    }

    pub(crate) fn observe_signals(&self) -> Option<crate::reactive::signal::SignalObservation> {
        Some(crate::reactive::signal::SignalObservation::new(
            self.signals.as_ref()?.clone(),
            self.signal_tree?,
            &self.rec,
        ))
    }

    pub fn children(&self) -> crate::view::Children {
        self.component_inputs.children.clone()
    }

    pub(crate) fn component_inputs(&self) -> crate::view::ComponentInputs {
        self.component_inputs.clone()
    }

    pub(crate) fn identity_parent(&self) -> Id {
        self.identity_parent.unwrap_or(self.scope)
    }

    pub(crate) fn with_identity_parent<R>(
        &mut self,
        parent: Option<Id>,
        build: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let previous = std::mem::replace(&mut self.identity_parent, parent);
        let result = build(self);
        self.identity_parent = previous;
        result
    }

    pub fn slot(
        &self,
        name: impl Into<crate::tree::slot::SlotName>,
    ) -> Option<crate::view::Children> {
        self.component_inputs.slot(name.into())
    }

    pub(crate) fn with_component_inputs<R>(
        &mut self,
        inputs: crate::view::ComponentInputs,
        build: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let previous = std::mem::replace(&mut self.component_inputs, inputs);
        let output = build(self);
        self.component_inputs = previous;
        output
    }

    /// Install a component's inputs for its whole subtree; returns the outer set.
    pub(crate) fn replace_component_inputs(
        &mut self,
        inputs: crate::view::ComponentInputs,
    ) -> crate::view::ComponentInputs {
        std::mem::replace(&mut self.component_inputs, inputs)
    }

    /// The cell for `part` in the component being built.
    ///
    /// The key is the component's declaration path plus `part`, so state survives a
    /// re-declaration and moves with a keyed component. `init` runs only on first use.
    pub fn use_signal<T: 'static>(&mut self, part: Id, init: impl FnOnce() -> T) -> Signal<T> {
        let Some(store) = self.signals.clone() else {
            panic!("use_signal needs a signal store: call Cx::attach_signals before building");
        };
        let id = self.signal_scope().with(("signal", part));
        Signal::new(&store, id, init)
    }

    /// Stop recording while an engine pass reads routing after the declarations are built.
    ///
    /// Those reads cannot change this frame's declarations — they are already built — so they
    /// must not be mistaken for app state that later builds depend on.
    pub fn mute(&self) -> bool {
        self.rec.borrow_mut().mute()
    }

    pub fn unmute(&self, was: bool) {
        self.rec.borrow_mut().unmute(was);
    }

    fn record(&self, dep: Dep) {
        if let Ok(mut rec) = self.rec.try_borrow_mut() {
            rec.push(dep);
        }
    }

    /// Attribute an external value read to the current declaration scope.
    pub fn track_dependency(&self, stamp: &crate::reactive::memo::DependencyStamp) {
        self.record(Dep::External(stamp.clone()));
    }

    /// A handle on the recorder, for a narrower context that must record on its own.
    pub fn recorder_handle(&self) -> Rc<RefCell<Recorder>> {
        Rc::clone(&self.rec)
    }

    /// Translate `id` through the host's catalog and record the reading scope.
    ///
    /// Language is an inherited host property, not a value a component owns, so its
    /// dependency is recorded directly against the signal the host installs.
    pub fn tr(&self, id: &str) -> String {
        self.record_translation(id);
        self.translations()
            .map(|source| source.text(id))
            .unwrap_or_else(|| id.to_string())
    }

    /// Translate `id` with named arguments.
    pub fn tr_with(&self, id: &str, args: &[(&str, crate::TranslationArg<'_>)]) -> String {
        self.record_translation(id);
        self.translations()
            .map(|source| source.text_with(id, args))
            .unwrap_or_else(|| id.to_string())
    }

    fn record_translation(&self, _id: &str) {
        let Some(store) = self.signals.as_ref() else {
            return;
        };
        let language = crate::reactive::signal::translation_signal_id();
        let signal = crate::reactive::signal::Signal::<()>::from_cell(store, language);
        let version = signal.version();
        // A translated scope depends on the language cell exactly as it would on any
        // signal it read, so the write reaches the scopes that translated and no others.
        self.rec.borrow_mut().push_signal_dep(language, version);
    }

    /// Whether the entries may stand, given the facts the app read outside every build.
    ///
    /// Called once per frame, before the app builds: it takes the previous frame's readings,
    /// which must cover a whole frame for the comparison to mean anything.
    pub fn settle_outside(&mut self) -> bool {
        let deps = self.rec.borrow_mut().take_unattributed();
        match self.cache.as_deref_mut() {
            Some(cache) => cache.settle_outside(&deps),
            None => true,
        }
    }

    /// Whether a build in this frame asked for the clock; resets the flag.
    pub fn take_time_driven(&mut self) -> bool {
        self.rec.borrow_mut().take_time_driven()
    }

    /// Whether this frame's builds read the raw pointer position; resets the flag.
    pub fn take_pointer_read(&mut self) -> bool {
        self.rec.borrow_mut().take_pointer_read()
    }

    /// Whether this frame's builds read the held modifiers; resets the flag.
    pub fn take_modifier_read(&mut self) -> bool {
        self.rec.borrow_mut().take_modifier_read()
    }

    /// Start recording the facts one element's build reads.
    pub fn begin_record(&mut self) {
        self.rec.borrow_mut().begin();
    }

    /// Stop recording and store the declaration under `key`, if it read any fact.
    ///
    /// A declaration that recorded nothing offers no way to prove it still holds; caching it
    /// would freeze the subtree for good, so it is kept out of the cache.
    pub fn end_record(&mut self, key: CachedKey, decl: crate::Decl) -> Rc<crate::Decl> {
        let (deps, mut whole, kids) = self.rec.borrow_mut().end_whole();
        // A declaration that declares an input's bytes is live state, not a projection of
        // its inputs: the engine edits that buffer in place, so replaying the declaration
        // would restore bytes the user already changed.
        if decl
            .data
            .params()
            .is_some_and(|params| params.text_input.is_some())
        {
            whole = false;
        }
        let decl = Rc::new(decl);
        let frame = self.frame;
        if let Some(cache) = self.cache.as_deref_mut() {
            cache.insert(
                key.id,
                Entry {
                    decl: Rc::clone(&decl),
                    deps,
                    props: key.props,
                    whole,
                    kids,
                    checked: frame,
                },
            );
        }
        decl
    }

    /// Note that the child just built was rebuilt: its parent's declaration must not be reused.
    pub fn note_rebuilt_child(&mut self) {
        self.rec.borrow_mut().note_rebuilt_child();
    }

    /// Note an element child built under the current frame, so its entry is validated first.
    pub fn note_element_child(&mut self, id: Id) {
        self.rec.borrow_mut().note_element_child(id);
    }

    /// The cached declaration for `key`, if it was built for facts that still hold.
    pub fn cached_decl(&mut self, key: CachedKey) -> Option<Rc<crate::Decl>> {
        self.cached_decl_matching(key, |_| true)
    }

    /// Same lookup, with the caller able to compare the cached declaration against its own
    /// inputs: a container's shell is app-built, so only a field-by-field match proves it.
    pub fn cached_decl_matching(
        &mut self,
        key: CachedKey,
        same: impl FnOnce(&crate::Decl) -> bool,
    ) -> Option<Rc<crate::Decl>> {
        // The element's own inputs are half of what the declaration was built from; when
        // they moved, every recorded fact may still hold and the entry is still stale.
        // `whole` is part of the proof: an entry built while a child was rebuilt embeds that
        // child's old declaration, so reusing it would freeze the change that caused it.
        let fresh = self
            .cache
            .as_ref()
            .and_then(|c| c.get(key.id))
            .is_some_and(|e| e.props == key.props && e.whole && same(&e.decl));
        if !fresh {
            if let Some(cache) = self.cache.as_deref_mut() {
                cache.note(false);
            }
            return None;
        }
        let key = key.id;
        let hit = self.validate(key);
        if let Some(cache) = self.cache.as_deref_mut() {
            cache.note(hit);
        }
        if hit {
            self.cache.as_ref()?.get(key).map(|e| Rc::clone(&e.decl))
        } else {
            None
        }
    }

    /// Whether `key` and every cached descendant still read the facts they were built from.
    fn validate(&mut self, key: Id) -> bool {
        let frame = self.frame;
        let (deps, kids) = {
            let Some(entry) = self.cache.as_ref().and_then(|c| c.get(key)) else {
                return false;
            };
            if entry.checked == frame {
                return true;
            }
            // Only the element children the build recorded can have entries. A declaration
            // child has none: its inputs belong to this entry's own fingerprint.
            let kids = entry.kids.clone();
            (entry.deps.clone(), kids)
        };
        // A stale entry can point back at an ancestor after the tree was reshaped; a loop
        // here would recurse forever, so a second visit is simply a miss.
        if !self.visiting.insert(key) {
            return false;
        }
        // Recording is muted while replaying: validation must not feed its own reads back.
        let was = self.rec.borrow_mut().mute();
        let now = self.now;
        let held = deps.iter().all(|dep| self.dep_holds(dep, now));
        self.rec.borrow_mut().unmute(was);
        if !held {
            self.visiting.remove(&key);
            return false;
        }
        if !kids.into_iter().all(|kid| self.validate(kid)) {
            self.visiting.remove(&key);
            return false;
        }
        self.visiting.remove(&key);
        if let Some(cache) = self.cache.as_deref_mut() {
            cache.mark_checked(key, frame);
        }
        true
    }

    fn dep_holds(&mut self, dep: &Dep, now: f64) -> bool {
        match dep {
            Dep::External(stamp) => !stamp.has_changed(),
            Dep::Signal(id, version) => self.signals.as_ref().is_some_and(|store| {
                store
                    .try_borrow()
                    .is_ok_and(|store| store.version(*id) == *version)
            }),
            Dep::Hovered(v) => self.hovered == *v,
            Dep::Pressed(v) => self.pressed == *v,
            Dep::Focused(v) => self.focused == *v,
            Dep::FocusVisible(v) => self.focus_visible == *v,
            Dep::Dismissed(v) => self.dismissed == *v,
            Dep::Shortcut(v) => self.shortcut == *v,
            Dep::Caret(v) => self.caret == *v,
            Dep::CaretInText(v) => self.caret_in_text == *v,
            Dep::Selection(v) => self.selection == *v,
            Dep::Preedit(v) => self.preedit == *v,
            Dep::InputEditResults(results) => self.edit_results == *results,
            Dep::Scroll {
                id,
                extent_w,
                extent_h,
                viewport_w,
                viewport_h,
                offset_x,
                offset_y,
                active,
            } => self
                .scrolls
                .iter()
                .find(|g| g.id == *id)
                .map(|g| {
                    g.extent_w == *extent_w
                        && g.extent_h == *extent_h
                        && g.viewport_w == *viewport_w
                        && g.viewport_h == *viewport_h
                        && g.offset_x == *offset_x
                        && g.offset_y == *offset_y
                        && g.active == *active
                })
                .unwrap_or(false),
            Dep::HoveredPath(v) => self.hovered_path == *v,
            Dep::PressedPath(v) => self.pressed_path == *v,
            Dep::HoveredWithin(id, v) => self.hovered_path.contains(id) == *v,
            Dep::HoveredScope(id, v) => self.hovered_scopes.contains(id) == *v,
            Dep::FocusedScope(id, v) => self.focused_scopes.contains(id) == *v,
            Dep::DraggingScope(id, v) => self.dragging_scopes.contains(id) == *v,
            Dep::DragTargetScope(id, v) => self.drag_target_scopes.contains(id) == *v,
            Dep::PressedWithin(id, v) => self.pressed_path.contains(id) == *v,
            Dep::ClickedWithin(id, v) => self.clicked_path.contains(id) == *v,
            Dep::ClicksWithin(id, v) => self.clicked_path.contains(id) && self.clicks == *v,
            Dep::ActivatedWithin(id, v) => self.activated_path.contains(id) == *v,
            Dep::DroppedWithin(id, v) => self.dropped_path.contains(id) == *v,
            Dep::DragOverWithin(id, v) => self.drag_path.contains(id) == *v,
            Dep::DragTypes(v) => self.drag_types == *v,
            Dep::DraggingWithin(id, v) => (self.drag_owner == Some(*id)) == *v,
            Dep::DragStarted(id, v) => self.drag_started_within_now(*id) == *v,
            Dep::Disabled(id, v) => self.disabled.contains(id) == *v,
            Dep::Local(v) => self.local == *v,
            Dep::DragStep(v) => self.drag_step == *v,
            Dep::PressOrigin(v) => self.press_origin == *v,
            Dep::Modifiers(bits) => {
                let m = self.modifiers;
                let now =
                    m.shift as u8 | (m.ctrl as u8) << 1 | (m.alt as u8) << 2 | (m.logo as u8) << 3;
                now == *bits
            }
            Dep::Anim { .. }
            | Dep::AnimColour { .. }
            | Dep::AnimStops { .. }
            | Dep::Value { .. }
            | Dep::Status { .. }
            | Dep::Age { .. } => crate::reactive::memo::anim_still_matches(self.anim, dep, now),
            Dep::Now(bits) => self.now.to_bits() == *bits,
            Dep::Size(w, h) => (self.width, self.height) == (*w, *h),
            Dep::Scale(bits) => self.scale.to_bits() == *bits,
            Dep::Dt(bits) => self.dt.to_bits() == *bits,
            Dep::Frame(f) => self.frame == *f,
            Dep::Pointer(p) => self.pointer == *p,
            Dep::Volatile => false,
        }
    }

    /// Attach this frame's routing; called once, before any node is built.
    pub fn route(&mut self, r: Routing) {
        self.hovered = r.hovered;
        self.pressed = r.pressed;
        self.clicked_path = r.clicked_path;
        self.clicks = r.clicks;
        self.activated_path = r.activated_path;
        self.dropped_path = r.dropped_path;
        self.drop_target = r.drop_target;
        self.drag_target = r.drag_target;
        self.drag_path = r.drag_path;
        self.drag_types = r.drag_types;
        self.focused = r.focused;
        self.focus_visible = r.focus_visible;
        self.dismissed = r.dismissed;
        self.shortcut = r.shortcut;
        self.input = r.input;
        self.shortcut_selection = r.shortcut_selection;
        self.caret = r.caret;
        self.caret_in_text = r.caret_in_text;
        self.selection = r.selection;
        self.preedit = r.preedit;
        self.hovered_path = r.hovered_path;
        self.hovered_scopes = r.hovered_scopes;
        self.focused_scopes = r.focused_scopes;
        self.dragging_scopes = r.dragging_scopes;
        self.drag_target_scopes = r.drag_target_scopes;
        self.pressed_path = r.pressed_path;
        self.drag_owner = r.drag_owner;
        self.drag_started = r.drag_started;
        self.drag_step = r.drag_step;
        self.press_origin = r.press_origin;
        self.local = r.local;
        self.disabled = r.disabled;
    }

    /// Whether a drag ended on this node or a descendant this frame.
    pub fn dropped_within(&self, id: Id) -> bool {
        let v = self.dropped_path.contains(&id);
        self.record(Dep::DroppedWithin(id, v));
        v
    }

    /// The node a drag was released onto this frame, when it accepts drops.
    ///
    /// Not recorded: it is only ever set on the frame `dropped_within` turns true, and
    /// cleared on the frame that turns it false, so that dependency already covers it.
    pub fn drop_target(&self) -> Option<Id> {
        self.drop_target
    }

    /// Whether a live drag is over this node or a descendant that accepts it.
    pub fn drag_over_within(&self, id: Id) -> bool {
        let v = self.drag_path.contains(&id);
        self.record(Dep::DragOverWithin(id, v));
        v
    }

    /// The node a live drag is over, when it accepts what the drag offers.
    ///
    /// Not recorded, for the same reason as [`Cx::drop_target`]: the ancestor path answers
    /// it, and that read is what the cache holds.
    pub fn drag_over(&self) -> Option<Id> {
        self.drag_target
    }

    /// The MIME types a live drag offers, best first; `None` when no drag is over the
    /// surface.
    pub fn drag_types(&self) -> Option<&[String]> {
        self.record(Dep::DragTypes(self.drag_types.clone()));
        self.drag_types.as_deref().map(Vec::as_slice)
    }

    /// Whether this node or a descendant was activated by the keyboard this frame; a snackbar
    /// action is a child of the bar that reports it, exactly as with `clicked_within`.
    pub fn activated_within(&self, id: Id) -> bool {
        let v = self.activated_path.contains(&id);
        self.record(Dep::ActivatedWithin(id, v));
        v
    }

    /// The popup a press outside it dismissed this frame, if any.
    pub fn dismissed(&self) -> Option<Id> {
        self.record(Dep::Dismissed(self.dismissed));
        self.dismissed
    }

    /// The chord that fired this frame, and the node that declared it.
    ///
    /// A burst may fire several; the engine answers them one per frame, in order.
    pub fn shortcut(&self) -> Option<(Id, crate::input::shortcut::ShortcutId)> {
        self.record(Dep::Shortcut(self.shortcut));
        self.shortcut
    }

    /// The live buffer of the text input `id`, on the frame a shortcut fired into it.
    ///
    /// An edit must be computed against the bytes it will be applied to. The app's parsed
    /// copy of the source is one frame behind the buffer, so a key that arrives in the same
    /// burst as typed text would otherwise be computed against the text before it.
    pub fn input_value(&self, id: Id) -> Option<&str> {
        self.input
            .as_ref()
            .filter(|(owner, _)| *owner == id)
            .map(|(_, value)| value.as_str())
    }

    /// The input `id` held selected when a shortcut fired into it.
    ///
    /// The frame answers a burst of keys, so the live selection may already belong to a later
    /// one: an edit computed from it would replace text the user selected after the chord.
    /// Only valid on a shortcut frame, like [`Cx::input_value`].
    pub fn shortcut_selection(&self, id: Id) -> Option<crate::render::selection::TextSelection> {
        self.shortcut_selection
            .filter(|(owner, _)| *owner == id)
            .map(|(_, selection)| selection)
    }

    /// Whether a click completed on this node or a descendant this frame.
    pub fn clicked_within(&self, id: Id) -> bool {
        let v = self.clicked_path.contains(&id);
        self.record(Dep::ClickedWithin(id, v));
        v
    }

    /// How many presses of one button the click on this node was part of.
    ///
    /// One is a single click, two a double, and a third press in the same burst reads three.
    /// Zero when the frame's click did not reach this node.
    pub fn clicks_within(&self, id: Id) -> u32 {
        let v = if self.clicked_path.contains(&id) {
            self.clicks
        } else {
            0
        };
        self.record(Dep::ClicksWithin(id, v));
        v
    }

    /// Whether this node is inert; a disabled ancestor makes every descendant inert.
    ///
    /// The answer describes the committed tree, so it lags the declaration a build is
    /// producing. For a look that must follow this frame's declaration, see
    /// [`Cx::inherited_disabled`] and record the final flag with [`Cx::note_disabled`].
    pub fn is_disabled(&self, id: Id) -> bool {
        let v = self.disabled.contains(&id);
        self.record(Dep::Disabled(id, v));
        v
    }

    /// Record the inertness a build folded for `id`, for the declaration cache.
    ///
    /// A builder knows its own declaration before the tree is committed; recording that
    /// value instead of last frame's keeps a cached subtree from outliving the flag it was
    /// built with.
    pub fn note_disabled(&self, id: Id, disabled: bool) {
        self.record(Dep::Disabled(id, disabled));
    }

    /// Whether the containers this build is inside declared themselves inert.
    pub fn inherited_disabled(&self) -> bool {
        self.inherited_disabled
    }

    /// Build `f` with `disabled` folded into the inertness its children inherit.
    ///
    /// A container calls this around its children so a look resolved during the build sees
    /// the ancestor's declaration now, rather than the inertness the last commit recorded.
    pub fn with_disabled_scope<R>(&mut self, disabled: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = self.inherited_disabled;
        self.inherited_disabled = outer || disabled;
        let value = f(self);
        self.inherited_disabled = outer;
        value
    }

    /// The pointer in the pressed node's own space.
    /// Pointer movement since the previous frame, while a drag is live.
    pub fn drag_step(&self) -> Option<Point> {
        self.record(Dep::DragStep(self.drag_step));
        self.drag_step
    }

    pub fn local(&self) -> Option<Point> {
        self.record(Dep::Local(self.local));
        self.local
    }

    /// Where the live press landed, in surface coordinates.
    ///
    /// The dragging object moves by `pointer - press_origin`, an absolute measurement that
    /// cannot drift: unlike a sum of per-event steps, it does not accumulate rounding or a
    /// frame's worth of stale input.
    pub fn press_origin(&self) -> Option<Point> {
        self.record(Dep::PressOrigin(self.press_origin));
        self.press_origin
    }

    pub fn hovered(&self) -> Option<Id> {
        self.record(Dep::Hovered(self.hovered));
        self.hovered
    }

    pub fn pressed(&self) -> Option<Id> {
        self.record(Dep::Pressed(self.pressed));
        self.pressed
    }

    /// True when focus arrived by keyboard, so a focus ring is expected.
    pub fn focus_visible(&self) -> bool {
        self.record(Dep::FocusVisible(self.focus_visible));
        self.focus_visible
    }

    pub fn focused(&self) -> Option<Id> {
        self.record(Dep::Focused(self.focused));
        self.focused
    }

    /// The caret's byte offset inside the text input `id`, when that input has focus.
    pub fn caret_for(&self, id: Id) -> Option<usize> {
        self.record(Dep::Caret(self.caret));
        self.caret
            .filter(|(at, _)| *at == id)
            .map(|(_, offset)| offset)
    }

    /// The caret's x inside the text node `id`, in that node's own layout space.
    ///
    /// Layout space, not visual: a control that scrolls text by this value must not read the
    /// offset it itself applied, or the scroll would chase its own tail.
    pub fn caret_in_text_for(&self, id: Id) -> Option<f32> {
        self.record(Dep::CaretInText(self.caret_in_text));
        self.caret_in_text
            .filter(|(at, _)| *at == id)
            .map(|(_, x)| x)
    }

    /// The selection inside the text node `id`, when the node is one of the blocks a
    /// selection covers.
    pub fn selection_for(&self, id: Id) -> Option<crate::render::selection::TextSelection> {
        self.record(Dep::Selection(std::rc::Rc::clone(&self.selection)));
        self.selection
            .iter()
            .find(|(owner, _)| *owner == id)
            .map(|(_, selection)| *selection)
    }

    /// Where structure reveal is cut from: the selection a live composition started
    /// with, else the live one.
    pub fn reveal_range_for(&self, id: Id) -> Option<std::ops::Range<usize>> {
        self.record(Dep::Selection(Rc::clone(&self.selection)));
        self.reveal
            .filter(|(owner, _)| *owner == id)
            .map(|(_, selection)| selection.range())
            .or_else(|| {
                self.selection
                    .iter()
                    .find(|(owner, _)| *owner == id)
                    .map(|(_, selection)| selection.range())
            })
    }

    /// The engine hands the selection a composition began with, once a preedit lives.
    pub fn set_reveal(&mut self, reveal: Option<(Id, crate::render::selection::TextSelection)>) {
        self.reveal = reveal;
    }

    /// The preedit string an input method is composing into `id`, if any.
    pub fn preedit_for(&self, id: Id) -> Option<crate::input::ime::Preedit> {
        self.record(Dep::Preedit(self.preedit.clone()));
        self.preedit
            .as_ref()
            .filter(|(owner, _)| *owner == id)
            .map(|(_, preedit)| preedit.clone())
    }

    /// The scroll geometry of the `SCROLL_OWNED` container `id`, both axes. `None` when
    /// `id` is not such a container this frame.
    ///
    /// The offset is the one this frame will paint at: an offset the build already asked
    /// for with [`set_scroll`](Self::set_scroll) is folded in, so a list that computes
    /// which rows to declare after asking the scroller to move declares the rows the
    /// frame actually shows. Reading last frame's offset there would leave the list
    /// windowed where it used to stand until an unrelated frame arrived to rebuild it.
    pub fn scroll_of(&self, id: Id) -> Option<ScrollGeom> {
        let mut got = self.scrolls.iter().find(|g| g.id == id).copied();
        if let Some(geom) = got.as_mut() {
            // Only a jump: an animated scroll still paints this frame where it started.
            for request in self.scroll_req.borrow().iter().filter(|request| {
                request.id == id
                    && request.options.behavior == crate::input::scroll::ScrollBehavior::Instant
            }) {
                let offset = request.options.position(ScrollOffset {
                    x: geom.offset_x,
                    y: geom.offset_y,
                });
                geom.offset_x = offset.x;
                geom.offset_y = offset.y;
            }
        }
        self.record(Dep::Scroll {
            id,
            extent_w: got.map(|g| g.extent_w).unwrap_or(0.0),
            extent_h: got.map(|g| g.extent_h).unwrap_or(0.0),
            viewport_w: got.map(|g| g.viewport_w).unwrap_or(0.0),
            viewport_h: got.map(|g| g.viewport_h).unwrap_or(0.0),
            offset_x: got.map(|g| g.offset_x).unwrap_or(0.0),
            offset_y: got.map(|g| g.offset_y).unwrap_or(0.0),
            active: got.is_some_and(|g| g.active),
        });
        got
    }

    /// Ask an engine-owned scroller to hold this offset. The engine merges the request
    /// after the view returns; a wheel it handled itself still wins over a stale request.
    ///
    /// The rest of this build reads the requested offset from
    /// [`scroll_of`](Self::scroll_of), so anything the app windows from the scroller after
    /// this call lines up with where the frame paints.
    pub fn set_scroll(&self, id: Id, x: f32, y: f32) {
        self.scroll_req.borrow_mut().push(ScrollRequest {
            id,
            options: crate::input::scroll::ScrollToOptions {
                x: Some(x),
                y: Some(y),
                behavior: crate::input::scroll::ScrollBehavior::Instant,
            },
        });
    }

    /// Ask an engine-owned scroller to travel to this offset under its own short ease-out,
    /// so a programmatic move eases the way a hand would instead of jumping.
    pub fn scroll_to(&self, id: Id, x: f32, y: f32) {
        self.scroll_req.borrow_mut().push(ScrollRequest {
            id,
            options: crate::input::scroll::ScrollToOptions {
                x: Some(x),
                y: Some(y),
                behavior: crate::input::scroll::ScrollBehavior::Smooth,
            },
        });
    }

    /// Take the offsets the app asked for; the engine calls this once the view returns.
    pub fn take_scroll_requests(&self) -> Vec<ScrollRequest> {
        std::mem::take(&mut self.scroll_req.borrow_mut())
    }

    /// Ask the nearest engine-owned scroller to keep `id` visible once this frame is laid
    /// out; WinUI's `BringIntoViewOnFocusChange`, stated by the control that needs it.
    pub fn bring_into_view(&self, id: Id) {
        self.bring_req.borrow_mut().push(id);
    }

    /// Take the nodes the build asked to keep visible; the engine calls this after the view.
    pub fn take_bring_requests(&self) -> Vec<Id> {
        std::mem::take(&mut self.bring_req.borrow_mut())
    }

    /// Ask an engine-owned text input to replace `range` with `text` and put the caret at
    /// `caret`. The engine merges the request after the view returns, records it in that
    /// input's history and reports the new buffer to the app, so a control that rewrites
    /// its own text stays one edit the user can undo — and the caret lands where the
    /// control says instead of where the old offset happens to point.
    pub fn edit_input(
        &self,
        owner: Id,
        range: Range<usize>,
        text: impl Into<String>,
        caret: usize,
    ) {
        self.edit_req.borrow_mut().push(InputEdit {
            expected: self
                .editors
                .iter()
                .find(|(id, _)| *id == owner)
                .map(|(_, stamp)| stamp.clone()),
            owner,
            range,
            text: text.into(),
            caret,
            selection: None,
            detached: false,
        });
    }

    /// Rewrite `range` of `owner`'s buffer without taking the caret: the press of a control
    /// inside a document input flips a byte the caret does not own, and whether that input
    /// has focus is beside the point. Its own caret, if it has one, moves by the edit alone.
    pub fn edit_input_detached(&self, owner: Id, range: Range<usize>, text: impl Into<String>) {
        let caret = range.start;
        self.edit_req.borrow_mut().push(InputEdit {
            expected: self
                .editors
                .iter()
                .find(|(id, _)| *id == owner)
                .map(|(_, stamp)| stamp.clone()),
            owner,
            range,
            text: text.into(),
            caret,
            selection: None,
            detached: true,
        });
    }

    /// Same as [`Cx::edit_input`], leaving `(anchor, caret)` selected. An edit that rewrites
    /// several lines — an indent over a selection — must keep them selected, or the next
    /// command would act on one line and the user would lose what they had chosen.
    pub fn edit_input_selecting(
        &self,
        owner: Id,
        range: Range<usize>,
        text: impl Into<String>,
        selection: (usize, usize),
    ) {
        self.edit_req.borrow_mut().push(InputEdit {
            expected: self
                .editors
                .iter()
                .find(|(id, _)| *id == owner)
                .map(|(_, stamp)| stamp.clone()),
            owner,
            range,
            text: text.into(),
            caret: selection.1,
            selection: Some(selection),
            detached: false,
        });
    }

    /// Take the edits the build asked for; the engine calls this once the view returns.
    pub fn take_input_edits(&self) -> Vec<InputEdit> {
        std::mem::take(&mut self.edit_req.borrow_mut())
    }

    #[doc(hidden)]
    pub fn set_editors(
        &mut self,
        editors: Vec<(Id, crate::input::edit::EditStamp)>,
        results: Vec<crate::input::edit::InputEditResult>,
    ) {
        self.editors = Rc::from(editors);
        self.edit_results = Rc::from(results);
    }

    /// Outcomes of programmatic edits from the preceding build, in submission order.
    pub fn input_edit_results(&self) -> &[crate::input::edit::InputEditResult] {
        self.record(Dep::InputEditResults(Rc::clone(&self.edit_results)));
        &self.edit_results
    }

    /// Ask for the keyboard focus on `id`.
    ///
    /// A request rather than a move: focus belongs to the engine, and the node it names may
    /// only exist from this very build — a canvas that opens a text field on a press has no
    /// field to press. It is the app's half of "click here and type": the engine applies it
    /// once this declaration is in the tree and laid out, which is when the node can be a
    /// focus stop at all.
    pub fn request_focus(&self, id: Id) {
        self.focus_req.borrow_mut().push(id);
    }

    /// Take the focus the build asked for; the engine calls this once the view returns.
    pub fn take_focus_requests(&self) -> Vec<Id> {
        std::mem::take(&mut self.focus_req.borrow_mut())
    }

    /// Ask the engine to show `items` at `at` on `owner`'s behalf.
    ///
    /// The request is drained after this build, once the declaration is laid out; a pick
    /// then arrives as `Change::MenuItem` on `owner`. A later request in the same build
    /// replaces an earlier one, so a frame shows at most one menu.
    pub fn open_menu(
        &self,
        owner: Id,
        at: crate::foundation::geom::Point,
        items: Vec<crate::menu::MenuItem>,
    ) {
        self.menu_req
            .borrow_mut()
            .push(MenuRequest { owner, at, items });
    }

    /// Take the menus the build asked for; the engine calls this once the view returns.
    pub fn take_menu_requests(&self) -> Vec<MenuRequest> {
        std::mem::take(&mut self.menu_req.borrow_mut())
    }

    /// Replace the open menu's rows when it still belongs to `owner`.
    ///
    /// The request is drained with `take_menu_requests`, so a build can open a menu and
    /// then correct it; a menu the owner no longer holds is left alone.
    pub fn update_menu(&self, owner: Id, items: Vec<crate::menu::MenuItem>) {
        *self.menu_update_req.borrow_mut() = Some(MenuUpdate { owner, items });
    }

    /// Take the row replacement the build asked for; the engine calls this after the view.
    pub fn take_menu_update(&self) -> Option<MenuUpdate> {
        self.menu_update_req.borrow_mut().take()
    }

    /// Ask the host to show the platform's own menu for `paths` at `at`.
    ///
    /// The request is drained after the view and run by the host once the frame has
    /// presented; a later request in the same build replaces an earlier one, because the
    /// platform's popup owns the user's next click.
    pub fn request_shell_menu(&self, paths: Vec<std::path::PathBuf>, at: Point) {
        *self.shell_menu_req.borrow_mut() = Some(ShellMenuRequest { paths, at });
    }

    /// Take the platform menu the build asked for; the engine calls this after the view.
    pub fn take_shell_menu_request(&self) -> Option<ShellMenuRequest> {
        self.shell_menu_req.borrow_mut().take()
    }

    /// Ask for the clipboard's content, for an app whose target has no caret.
    ///
    /// The answer arrives as `Event::Paste`; the engine routes it to the focused node, or
    /// the root when nothing is focused, as `Change::Paste` when no editor takes it.
    pub fn request_paste(&self) {
        self.paste_req.set(true);
    }

    /// Take whether the build asked for a paste; the engine calls this once the view returns.
    pub fn take_paste_request(&self) -> bool {
        self.paste_req.replace(false)
    }

    /// Put `text` on the clipboard, as a copy button in a control does.
    ///
    /// A request, not a write: the platform owns the clipboard, and the engine drains this
    /// after the build the same way it drains edits.
    pub fn copy_text(&self, text: impl Into<String>) {
        self.host_requests.borrow_mut().push(HostRequest::Copy(
            crate::input::clipboard::ClipboardContent::Text(text.into()),
        ));
    }

    /// Put opaque bytes on the clipboard under one MIME type, such as a PNG image.
    ///
    /// Same contract as [`copy_text`](Self::copy_text): a request the engine drains after
    /// the build.
    pub fn copy_bytes(&self, mime: impl Into<String>, data: impl Into<std::sync::Arc<Vec<u8>>>) {
        self.host_requests.borrow_mut().push(HostRequest::Copy(
            crate::input::clipboard::ClipboardContent::Bytes {
                mime: mime.into(),
                data: data.into(),
            },
        ));
    }

    /// Put a path list on the clipboard, copied or cut.
    ///
    /// The backend writes the platform's own file-list form (`CF_HDROP` on Windows,
    /// `text/uri-list` on Wayland) and the cut marker, when it has one.
    pub fn copy_files(&self, paths: &[std::path::PathBuf], effect: crate::input::dnd::DropEffect) {
        self.host_requests.borrow_mut().push(HostRequest::Copy(
            crate::input::clipboard::ClipboardContent::Files {
                paths: paths.to_vec(),
                effect,
            },
        ));
    }

    /// Take the copies the build asked for; the engine calls this once the view returns.
    pub fn take_copies(&self) -> Vec<crate::input::clipboard::ClipboardContent> {
        self.host_requests
            .borrow_mut()
            .extract_if(.., |request| matches!(request, HostRequest::Copy(_)))
            .filter_map(|request| match request {
                HostRequest::Copy(content) => Some(content),
                _ => None,
            })
            .collect()
    }

    #[doc(hidden)]
    pub fn take_host_requests(&self) -> Vec<HostRequest> {
        std::mem::take(&mut self.host_requests.borrow_mut())
    }

    /// Hand the engine a picture this build produced, under its stable texture id.
    ///
    /// A request, not a registration: the engine owns the texture table and drains this
    /// after the view returns, so the frame that produced the pixels paints them. The picture
    /// is dropped once that frame is painted; one that must outlive it is registered on the
    /// loop instead.
    pub fn register_image(&self, entry: crate::render::draw::ImageEntry) {
        self.image_req.borrow_mut().push((self.scope, entry));
    }

    /// Take the pictures the build registered; the engine calls this once the view returns.
    pub fn take_image_requests(&self) -> Vec<crate::render::draw::ImageEntry> {
        if let Some(entries) = self.retained_images.borrow_mut().take() {
            return entries;
        }
        std::mem::take(&mut *self.image_req.borrow_mut())
            .into_iter()
            .map(|(_, entry)| entry)
            .collect()
    }

    /// Declare a canvas this build wants painted, keyed by its stable id.
    ///
    /// The list is in the canvas's own pixels. The engine repaints the target only when
    /// `version` or `size` changes, so a build may hand the same list every frame.
    pub fn canvas(&self, canvas: crate::render::draw::Canvas) {
        self.canvas_req.borrow_mut().push((self.scope, canvas));
    }

    /// Take the canvases the build declared; the engine calls this once the view returns.
    pub fn take_canvas_requests(&self) -> Vec<crate::render::draw::Canvas> {
        if let Some(canvases) = self.retained_canvases.borrow_mut().take() {
            return canvases;
        }
        std::mem::take(&mut *self.canvas_req.borrow_mut())
            .into_iter()
            .map(|(_, canvas)| canvas)
            .collect()
    }

    pub(crate) fn retain_resources(
        &self,
        live: &crate::foundation::collections::FastSet<Id>,
        full: bool,
        images: &mut FastMap<Id, Rc<Vec<crate::render::draw::ImageEntry>>>,
        canvases: &mut FastMap<Id, Rc<Vec<crate::render::draw::Canvas>>>,
    ) {
        let mut declared = std::mem::take(&mut *self.resource_scopes.borrow_mut());
        if full {
            declared.insert(crate::tree::template::ROOT_SCOPE);
        }
        images.retain(|scope, _| live.contains(scope) && !declared.contains(scope));
        canvases.retain(|scope, _| live.contains(scope) && !declared.contains(scope));
        for (scope, entry) in std::mem::take(&mut *self.image_req.borrow_mut()) {
            if live.contains(&scope) {
                Rc::make_mut(images.entry(scope).or_default()).push(entry);
            }
        }
        for (scope, canvas) in std::mem::take(&mut *self.canvas_req.borrow_mut()) {
            if live.contains(&scope) {
                Rc::make_mut(canvases.entry(scope).or_default()).push(canvas);
            }
        }
        *self.retained_images.borrow_mut() = Some(
            images
                .values()
                .flat_map(|entries| entries.iter())
                .cloned()
                .collect(),
        );
        *self.retained_canvases.borrow_mut() = Some(
            canvases
                .values()
                .flat_map(|entries| entries.iter())
                .cloned()
                .collect(),
        );
    }

    /// Ask the host to close this surface after the frame, as a document window does when
    /// its own state says it is finished. The app does not own the surface, so this is a
    /// request like a copy, not an action.
    pub fn close_window(&self) {
        self.host_requests.borrow_mut().push(HostRequest::Close);
    }

    /// Whether the build asked for a close; the engine takes it once per frame.
    pub fn take_close_request(&self) -> bool {
        self.host_requests
            .borrow_mut()
            .extract_if(.., |request| matches!(request, HostRequest::Close))
            .count()
            != 0
    }

    /// Move the pointer by `(dx, dy)` logical points, as a keyboard-driven cursor does.
    ///
    /// A step, not a position: the pointer may not be over this surface, and only the
    /// engine knows where it is and how far the surface reaches. The platform may refuse
    /// (no protocol for it, or no pointer focus), and then nothing moves.
    pub fn nudge_pointer(&self, dx: f32, dy: f32) {
        self.host_requests
            .borrow_mut()
            .push(HostRequest::NudgePointer { dx, dy });
    }

    /// Take the steps the build asked for; the engine calls this once the view returns.
    pub fn take_pointer_nudges(&self) -> Vec<(f32, f32)> {
        self.host_requests
            .borrow_mut()
            .extract_if(.., |request| {
                matches!(request, HostRequest::NudgePointer { .. })
            })
            .filter_map(|request| match request {
                HostRequest::NudgePointer { dx, dy } => Some((dx, dy)),
                _ => None,
            })
            .collect()
    }

    /// Hand the build the frame's scroll geometry; the engine calls this before the view.
    pub fn set_scrolls(&mut self, scrolls: Vec<ScrollGeom>) {
        self.scrolls = scrolls;
    }

    pub fn hovered_path(&self) -> &[Id] {
        self.record(Dep::HoveredPath(self.hovered_path.clone()));
        &self.hovered_path
    }

    pub fn pressed_path(&self) -> &[Id] {
        self.record(Dep::PressedPath(self.pressed_path.clone()));
        &self.pressed_path
    }

    /// Whether the pointer is over `id` or anywhere inside it.
    ///
    /// `hovered` alone is the topmost node, so a container is never reported while the
    /// pointer is over its children; the ancestor path answers the container question.
    pub fn hovered_within(&self, id: Id) -> bool {
        let v = self.hovered_path.contains(&id);
        self.record(Dep::HoveredWithin(id, v));
        v
    }

    /// Whether the pointer is over any node this component declared.
    ///
    /// A template never sees its own routing id, so the engine reports hover against the
    /// declaration path the reconciler gave the component instead.
    pub fn hovered_in_component(&self) -> bool {
        let v = self.hovered_scopes.contains(&self.scope);
        self.record(Dep::HoveredScope(self.scope, v));
        v
    }

    /// Whether keyboard focus is on a node this component declared.
    pub fn focused_in_component(&self) -> bool {
        let v = self.focused_scopes.contains(&self.scope);
        self.record(Dep::FocusedScope(self.scope, v));
        v
    }

    /// Whether a drag that started inside this component is live.
    pub fn dragging_in_component(&self) -> bool {
        let v = self.dragging_scopes.contains(&self.scope);
        self.record(Dep::DraggingScope(self.scope, v));
        v
    }

    /// Whether a live drag is over a node this component declared.
    pub fn drag_target_in_component(&self) -> bool {
        let v = self.drag_target_scopes.contains(&self.scope);
        self.record(Dep::DragTargetScope(self.scope, v));
        v
    }

    pub fn pressed_within(&self, id: Id) -> bool {
        let v = self.pressed_path.contains(&id);
        self.record(Dep::PressedWithin(id, v));
        v
    }

    /// Whether a drag that started inside `id` is in progress.
    pub fn dragging_within(&self, id: Id) -> bool {
        let v = self.drag_owner == Some(id);
        self.record(Dep::DraggingWithin(id, v));
        v
    }

    /// Whether the press on `id` has become a real drag, past `DRAG_THRESHOLD`.
    ///
    /// `dragging_within` is armed at the press so a control can hold its value for the whole
    /// gesture; this one starts only when the pointer actually travels, so a tap stays a tap.
    pub fn drag_started_within(&self, id: Id) -> bool {
        let v = self.drag_started_within_now(id);
        self.record(Dep::DragStarted(id, v));
        v
    }

    fn drag_started_within_now(&self, id: Id) -> bool {
        self.drag_started && self.drag_owner == Some(id)
    }

    /// Drive one animation instance toward `target` and read this frame's value.
    pub fn animate(&mut self, id: Id, target: f32, spec: AnimSpec) -> f32 {
        let v = self.anim.animate(id, target, spec, self.now);
        self.record(Dep::Anim {
            id,
            target,
            spec,
            value: v,
        });
        v
    }

    /// Drive one colour toward `target` and read this frame's value.
    ///
    /// All four channels share one clock, so a colour never desyncs from itself.
    pub fn animate_colour(
        &mut self,
        id: Id,
        target: crate::foundation::geom::Color,
        spec: AnimSpec,
    ) -> crate::foundation::geom::Color {
        let v = self.anim.animate_colour(id, target, spec, self.now);
        self.record(Dep::AnimColour {
            id,
            target,
            spec,
            value: v,
        });
        v
    }

    /// The current value without asking it to move.
    pub fn value(&self, id: Id) -> f32 {
        let v = self.anim.value(id, self.now).unwrap_or(0.0);
        self.record(Dep::Value { id, value: v });
        v
    }

    /// Drive one spring instance in engine seconds and read its state this frame.
    ///
    /// Velocity is in the target's units per second. A spring keeps the loop awake
    /// until it rests, so a control that stops calling it stops asking for frames.
    pub fn spring(
        &mut self,
        id: Id,
        target: f32,
        stiffness: f32,
        damping: f32,
    ) -> crate::reactive::anim::SpringState {
        let state = self.anim.spring(id, target, stiffness, damping, self.now);
        self.record(Dep::Value { id, value: state.x });
        state
    }

    /// [`spring`](Self::spring) that starts at `hint` units/s when the target changes.
    pub fn spring_hinted(
        &mut self,
        id: Id,
        target: f32,
        stiffness: f32,
        damping: f32,
        hint: f32,
    ) -> crate::reactive::anim::SpringState {
        let state = self
            .anim
            .spring_hinted(id, target, stiffness, damping, hint, self.now);
        self.record(Dep::Value { id, value: state.x });
        state
    }

    /// The spring's current state without advancing it.
    ///
    /// Unlike [`spring`](Self::spring) this does not retarget; it is for choosing
    /// which spring to hand an id to.
    pub fn spring_value(&self, id: Id) -> Option<crate::reactive::anim::SpringState> {
        self.anim.spring_value(id)
    }

    /// Drop a spring so its next drive starts at the target instead of the old
    /// trajectory.
    pub fn forget_spring(&mut self, id: Id) {
        self.anim.forget_spring(id);
    }

    /// Seconds since this id first asked: a loop's own clock, zero on the first frame.
    ///
    /// Reading it asks for every frame; a control that stops reading stops asking.
    pub fn age(&mut self, id: Id) -> f32 {
        let age = self.anim.age(id, self.now) as f32;
        self.record(Dep::Age { id, age });
        age
    }

    /// Reset an age clock so its next read starts from zero.
    ///
    /// A control that restarts a hold or a repeating gesture calls this at the edge; the
    /// next [`age`](Self::age) read begins a fresh interval instead of continuing the old
    /// one.
    pub fn forget_age(&mut self, id: Id) {
        self.anim.forget_age(id);
    }

    /// Borrow the same facts and store again, so a wrapper can hold it for one build.
    pub fn reborrow(&mut self) -> Cx<'_> {
        Cx {
            component_executions: Rc::clone(&self.component_executions),
            frame: self.frame,
            width: self.width,
            height: self.height,
            now: self.now,
            dt: self.dt,
            scale: self.scale,
            pointer: self.pointer,
            modifiers: self.modifiers,
            hovered: self.hovered,
            pressed: self.pressed,
            clicked_path: self.clicked_path.clone(),
            clicks: self.clicks,
            activated_path: self.activated_path.clone(),
            dropped_path: self.dropped_path.clone(),
            drop_target: self.drop_target,
            drag_target: self.drag_target,
            drag_path: self.drag_path.clone(),
            drag_types: self.drag_types.clone(),
            focused: self.focused,
            focus_visible: self.focus_visible,
            dismissed: self.dismissed,
            shortcut: self.shortcut,
            input: self.input.clone(),
            shortcut_selection: self.shortcut_selection,
            caret: self.caret,
            caret_in_text: self.caret_in_text,
            selection: Rc::clone(&self.selection),
            reveal: self.reveal,
            preedit: self.preedit.clone(),
            scrolls: self.scrolls.clone(),
            scroll_req: Rc::clone(&self.scroll_req),
            bring_req: Rc::clone(&self.bring_req),
            edit_req: Rc::clone(&self.edit_req),
            editors: Rc::clone(&self.editors),
            edit_results: Rc::clone(&self.edit_results),
            focus_req: Rc::clone(&self.focus_req),
            menu_req: Rc::clone(&self.menu_req),
            menu_update_req: Rc::clone(&self.menu_update_req),
            shell_menu_req: Rc::clone(&self.shell_menu_req),
            paste_req: Rc::clone(&self.paste_req),
            host_requests: Rc::clone(&self.host_requests),
            image_req: Rc::clone(&self.image_req),
            canvas_req: Rc::clone(&self.canvas_req),
            resource_scopes: Rc::clone(&self.resource_scopes),
            retained_images: Rc::clone(&self.retained_images),
            retained_canvases: Rc::clone(&self.retained_canvases),
            hovered_path: self.hovered_path.clone(),
            hovered_scopes: self.hovered_scopes.clone(),
            focused_scopes: self.focused_scopes.clone(),
            dragging_scopes: self.dragging_scopes.clone(),
            drag_target_scopes: self.drag_target_scopes.clone(),
            pressed_path: self.pressed_path.clone(),
            disabled: self.disabled.clone(),
            inherited_disabled: self.inherited_disabled,
            drag_owner: self.drag_owner,
            drag_started: self.drag_started,
            drag_step: self.drag_step,
            press_origin: self.press_origin,
            local: self.local,
            anim: self.anim,
            rec: Rc::clone(&self.rec),
            tree: self.tree,
            cache: self.cache.as_deref_mut(),
            signals: self.signals.clone(),
            signal_tree: self.signal_tree,
            signal_observation: None,
            reuse: None,
            pending_build_scopes: crate::foundation::collections::FastSet::default(),
            scope: self.scope,
            task_mounts: self.task_mounts.clone(),
            event_runtime: self.event_runtime.clone(),
            task_override: self.task_override.clone(),
            component_inputs: self.component_inputs.clone(),
            identity_parent: self.identity_parent,
            visiting: crate::foundation::collections::FastSet::default(),
            measure: self.measure.clone(),
            math: self.math.clone(),
            math_edit: self.math_edit.clone(),
            env: self.env.clone(),
            style_resolver: self.style_resolver.clone(),
            style_env: self.style_env.clone(),
        }
    }

    /// The store itself, for a wrapper that hands one node at a time to a control.
    pub fn anim_mut(&mut self) -> &mut AnimStore {
        self.anim
    }

    /// One instance's state; read it *after* retargeting so it describes this frame.
    pub fn status(&self, id: Id) -> Option<crate::reactive::anim::Status> {
        let status = self.anim.status(id, self.now);
        self.record(Dep::Status { id, status });
        status
    }

    /// The retained tree, when a caller needs geometry the declarations do not carry.
    ///
    /// Attached by the engine before the view runs; a build then reads last frame's layout,
    /// which is what a strip measuring its siblings for a drop needs.
    pub fn attach_tree(&mut self, tree: &'a Tree) {
        self.tree = Some(tree);
    }

    /// The rect `id` occupied in the last layout, if it exists and a tree is attached.
    ///
    /// Volatile: the engine cannot replay a layout, so no cached declaration survives it.
    pub fn rect_of(&self, id: Id) -> Option<crate::foundation::geom::Rect> {
        let tree = self.tree?;
        self.record(Dep::Volatile);
        let nid: NodeId = tree.find_by_id(id)?;
        tree.get(nid).map(|n| n.visual_rect())
    }

    /// The constraints layout measured this node under last frame.
    ///
    /// A control that must size itself to its parent — a text field whose wrap width is
    /// its slot, a grid that picks its column count from the space — reads them here.
    /// Build runs before layout, so these are the previous frame's: a resize reaches the
    /// control one frame later, the same lag `rect_of` has. `None` before the node has
    /// been laid out once. The constraints are the slot the parent offers, not the size
    /// the node chose inside it, so a hugged child still learns it could have been wider.
    pub fn constraints_of(&self, id: Id) -> Option<crate::layout::Constraints> {
        let tree = self.tree?;
        self.record(Dep::Volatile);
        let nid: NodeId = tree.find_by_id(id)?;
        tree.get(nid)
            .and_then(|n| n.last_measure)
            .map(|measure| measure.constraints)
    }

    /// The frame serial.
    pub fn frame(&self) -> u64 {
        self.record(Dep::Frame(self.frame));
        self.frame
    }

    /// The frame clock, recording a dependency: any reader rebuilds next frame.
    pub fn now(&self) -> f64 {
        self.record(Dep::Now(self.now.to_bits()));
        self.now
    }

    /// The clock without recording, for snapshotting a narrower context.
    pub fn clock(&self) -> f64 {
        self.now
    }

    pub fn dt(&self) -> f32 {
        self.record(Dep::Dt(self.dt.to_bits()));
        self.dt
    }

    pub fn scale(&self) -> f32 {
        self.record(Dep::Scale(self.scale.to_bits()));
        self.scale
    }

    pub fn pointer(&self) -> Option<Point> {
        self.record(Dep::Pointer(self.pointer));
        self.pointer
    }

    /// Set the held modifiers for this build; the engine does it once per frame.
    pub fn set_modifiers(&mut self, modifiers: crate::input::event::Modifiers) {
        self.modifiers = modifiers;
    }

    /// Held modifiers, as of the last input event.
    pub fn modifiers(&self) -> crate::input::event::Modifiers {
        let m = self.modifiers;
        self.record(Dep::Modifiers(
            m.shift as u8 | (m.ctrl as u8) << 1 | (m.alt as u8) << 2 | (m.logo as u8) << 3,
        ));
        m
    }

    pub fn width(&self) -> u32 {
        self.record(Dep::Size(self.width, self.height));
        self.width
    }

    pub fn height(&self) -> u32 {
        self.record(Dep::Size(self.width, self.height));
        self.height
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Easing;

    fn cx<'a>(anim: &'a mut AnimStore) -> Cx<'a> {
        Cx::new(anim, 3, 200, 100, 5.0, 0.016, 2.0, None)
    }

    #[test]
    fn an_animation_written_here_is_readable_through_the_same_context() {
        // One store, one clock: a write and a read must agree inside the same frame.
        let mut anim = AnimStore::new();
        let mut cx = cx(&mut anim);
        let key = Id::str("k");
        cx.animate(key, 1.0, AnimSpec::new(0.1, Easing::Linear));
        assert_eq!(cx.value(key), 1.0, "first call settles at the target");
    }

    #[test]
    fn a_spring_written_here_travels_and_can_be_forgotten() {
        let mut anim = AnimStore::new();
        let key = Id::str("spring");
        {
            let mut first = Cx::new(&mut anim, 1, 200, 100, 0.0, 0.016, 1.0, None);
            // The first drive settles at its target, so retargeting is what moves it.
            assert_eq!(first.spring(key, 0.0, 400.0, 40.0).x, 0.0);
        }
        let mut second = Cx::new(&mut anim, 2, 200, 100, 0.016, 0.016, 1.0, None);
        let stepped = second.spring(key, 1.0, 400.0, 40.0);
        assert!(
            stepped.x > 0.0 && stepped.x < 1.0,
            "the spring travels toward the new target in one frame: {stepped:?}"
        );
        assert_eq!(
            second.spring_value(key).map(|state| state.x),
            Some(stepped.x)
        );
        second.forget_spring(key);
        assert!(second.spring_value(key).is_none());
    }

    #[test]
    fn an_age_clock_can_be_restarted() {
        let mut anim = AnimStore::new();
        let key = Id::str("age");
        {
            let mut first = Cx::new(&mut anim, 1, 200, 100, 1.0, 0.016, 1.0, None);
            assert_eq!(first.age(key), 0.0, "the first read is the clock's birth");
        }
        {
            let mut second = Cx::new(&mut anim, 2, 200, 100, 1.5, 0.016, 1.0, None);
            assert_eq!(second.age(key), 0.5);
            second.forget_age(key);
        }
        let mut third = Cx::new(&mut anim, 3, 200, 100, 1.516, 0.016, 1.0, None);
        assert!(
            third.age(key) < 0.02,
            "the next read starts a fresh interval"
        );
    }
}
